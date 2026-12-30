//! What goes over the network: encoded, framed and signed by the code that upstream's nodes use.

use std::{io, slice};

use futures::{FutureExt, SinkExt};
use nimiq_block::{Block, MacroBody, MicroBody};
use nimiq_blockchain_interface::Direction;
use nimiq_consensus::messages::{
    BlockError, BlockHeaderMessage, BlockHeaderTopic, Checkpoint, MacroChain, MacroChainError,
    RequestBlock, RequestHead, RequestMacroChain, RequestMissingBlocks, ResponseBlocks,
    ResponseBlocksError, ResponseHead, ResponseTransactionProofError,
};
use nimiq_hash::Blake2bHash;
use nimiq_keys::Address;
use nimiq_network_interface::{
    network::Topic,
    peer_info::{NodeType, Services},
    request::{InboundRequestError, RequestCommon, RequestSerialize, RequestType},
    validator_record::ValidatorRecord,
};
use nimiq_network_libp2p::{
    discovery::{
        message_codec::MessageWriter,
        peer_contacts::{PeerContact, SignedPeerContact},
        protocol::{ChallengeNonce, DiscoveryMessage},
    },
    dispatch::codecs::MessageCodec,
    libp2p::{
        gossipsub::{IdentTopic, Message},
        identity::PublicKey,
        request_response::Codec,
        Multiaddr, PeerId, StreamProtocol,
    },
    Keypair,
};
use nimiq_primitives::policy::Policy;
use nimiq_serde::{Deserialize, Serialize};
use nimiq_utils::tagged_signing::{TaggedKeyPair, TaggedSignable, TaggedSignature};
use serde_json::{json, Value};

use crate::{
    network,
    recorder::{hex_of, variant, Recorder},
    world::{Opts, World, NETWORK, NOW},
};

const PROTOCOL: StreamProtocol = StreamProtocol::new("/nimiq/reqres/0.0.1");
/// In seconds, unlike all other times here.
const TIME: u64 = NOW / 1000;

pub fn fixtures() -> Value {
    let w = &mut World::new(50, 5);
    let chain = Chain::new(w);
    let keys = keys(w);
    let contacts = contacts(w, &keys);
    json!({"identities": keys.iter().map(identity).collect::<Vec<_>>(),
        "requests": requests(w, &chain), "responses": responses(&chain),
        "network_errors": network_errors(),
        "contacts": contacts.iter().map(describe_contact).collect::<Vec<_>>(),
        "discovery": discovery(w, &contacts), "gossip": gossip(&chain)})
}

/// Writing into memory never has to wait.
fn finish(write: impl Future<Output = io::Result<()>>) {
    write.now_or_never().unwrap().unwrap();
}

/// Two epochs, a checkpoint block, and four blocks after it, one of them a skip block.
struct Chain {
    elections: Vec<Block>,
    checkpoint: Block,
    tail: Vec<Block>,
}

impl Chain {
    fn new(w: &mut World) -> Chain {
        let genesis = w.genesis(w.set(&[(0, 200), (1, 112), (3, 200)]), 1);
        let mut r = Recorder::new(NETWORK, &genesis, NOW);
        let mut push_macro = |number: fn(u32) -> u32| {
            let head = r.head();
            let number = number(head.block_number());
            let block = w.macro_at(&r.light.read(), &head, number, Opts::default());
            assert_eq!(r.push_macro("", &block), "Extended");
            block
        };
        let elections =
            (0..2).map(|_| push_macro(Policy::election_block_after)).collect::<Vec<_>>();
        let checkpoint = push_macro(Policy::macro_block_after);
        let tail = [false, false, true, false]
            .map(|skip| {
                let block = w.next(&r.light.read(), &r.head(), skip);
                assert_eq!(r.push("", &block), "Extended");
                block
            })
            .to_vec();
        Chain { elections, checkpoint, tail }
    }
}

fn describe_block(block: &Block) -> Value {
    let kind = match block {
        Block::Macro(_) if block.is_election() => "election",
        Block::Macro(_) => "checkpoint",
        Block::Micro(_) if block.is_skip() => "skip",
        Block::Micro(_) => "micro",
    };
    json!({"kind": kind, "number": block.block_number(), "hash": block.hash().to_hex(),
        "bytes": hex_of(block)})
}

// Request and response

/// The type, content and encoding of a request.
pub fn describe_request<R: RequestCommon>(request: &R) -> Value {
    let payload = request.serialize_request();
    assert_eq!(R::deserialize_request(&payload).unwrap().serialize_request(), payload);
    json!({"type": R::type_name::<R>(), "type_id": R::TYPE_ID,
        "marker": RequestType::from_request::<R>().0,
        "content": request, "payload": hex::encode(payload)})
}

fn request<R: RequestCommon>(request: R) -> Value {
    let mut frame = vec![];
    finish(MessageCodec.write_request(&PROTOCOL, &mut frame, Some(request.serialize_request())));
    let mut v = describe_request(&request);
    v["frame"] = json!(hex::encode(frame));
    v
}

fn requests(w: &mut World, chain: &Chain) -> Vec<Value> {
    let (election, checkpoint) = (chain.elections[1].hash(), chain.checkpoint.hash());
    let mut out = vec![
        request(RequestHead {}),
        request(RequestMacroChain { locators: vec![election.clone()], max_epochs: 100 }),
        request(RequestMacroChain {
            locators: vec![checkpoint.clone(), election.clone()],
            max_epochs: 1000,
        }),
        request(RequestBlock { hash: election, include_body: false }),
    ];
    for direction in [Direction::Backward, Direction::Forward] {
        for count in [1, 60] {
            out.push(request(RequestMissingBlocks {
                target_hash: chain.tail[3].hash(),
                include_body: false,
                locators: (0..count).map(|_| Blake2bHash(w.bytes32())).collect(),
                direction,
            }));
        }
    }
    out
}

fn response_frame(payload: &[u8]) -> String {
    let mut frame = vec![];
    finish(MessageCodec.write_response(&PROTOCOL, &mut frame, Some(payload.to_vec())));
    hex::encode(frame)
}

/// An answer to `R`, in the wrapper that it gets from `respond` in `network-libp2p/src/network.rs`.
pub fn response_payload<R: RequestCommon>(response: &R::Response) -> Vec<u8> {
    Ok::<_, InboundRequestError>(response).serialize_to_vec()
}

fn response<R: RequestCommon>(note: &str, response: R::Response, content: Content<R>) -> Value {
    read_response::<R>(note, response_payload::<R>(&response), content)
}

/// The content of a response, or the name of its error.
pub type Content<R> = fn(<R as RequestCommon>::Response) -> Result<Value, String>;

/// What upstream reads in `payload` when it is the answer to `R`.
fn read_response<R: RequestCommon>(note: &str, payload: Vec<u8>, content: Content<R>) -> Value {
    // As in `request_impl` in `network-libp2p/src/network.rs`.
    let (response, rest) =
        <Result<R::Response, InboundRequestError>>::deserialize_take(&payload).unwrap();
    assert!(rest.is_empty());
    let content = content(response.unwrap());
    json!({"request": R::type_name::<R>(), "note": note, "error": content.as_ref().err(),
        "content": content.as_ref().ok(), "payload": hex::encode(&payload),
        "frame": response_frame(&payload)})
}

fn responses(chain: &Chain) -> Vec<Value> {
    let macro_chain: Content<RequestMacroChain> =
        |r| r.map(|c| json!(c)).map_err(|e| variant(&e));
    let one_block: Content<RequestBlock> =
        |r| r.map(|b| describe_block(&b)).map_err(|e| variant(&e));
    let blocks: Content<RequestMissingBlocks> = |r| {
        r.map(|r| r.blocks.iter().map(describe_block).collect()).map_err(|e| variant(&e))
    };

    let head = &chain.tail[3];
    let head = ResponseHead {
        block_number: head.block_number(),
        block_hash: head.hash(),
        macro_hash: chain.checkpoint.hash(),
        election_hash: chain.elections[1].hash(),
    };
    let mut out = vec![response::<RequestHead>("", head, |r| Ok(json!(r)))];

    let epochs: Vec<_> = chain.elections.iter().map(Block::hash).collect();
    let checkpoint = Some(Checkpoint {
        block_number: chain.checkpoint.block_number(),
        hash: chain.checkpoint.hash(),
    });
    for (note, epochs, checkpoint) in [
        ("nothing new", vec![], None),
        ("only a checkpoint block", vec![], checkpoint.clone()),
        ("only epochs", epochs.clone(), None),
        ("both", epochs, checkpoint),
    ] {
        let answer = Ok(MacroChain { epochs, checkpoint });
        out.push(response::<RequestMacroChain>(note, answer, macro_chain));
    }
    for e in [
        MacroChainError::UnknownLocators,
        MacroChainError::TooManyLocators,
        MacroChainError::Other,
    ] {
        out.push(response::<RequestMacroChain>("", Err(e), macro_chain));
    }

    for block in [&chain.tail[3], &chain.elections[1]] {
        out.push(response::<RequestBlock>("", Ok(block.clone()), one_block));
    }
    for e in [BlockError::TargetHashNotFound, BlockError::ResponseHashMismatch, BlockError::Other] {
        out.push(response::<RequestBlock>("", Err(e), one_block));
    }

    for (note, list) in [
        ("no blocks", vec![]),
        ("micro blocks and a skip block", chain.tail.clone()),
        ("a checkpoint block first", [slice::from_ref(&chain.checkpoint), &chain.tail].concat()),
    ] {
        let answer = Ok(ResponseBlocks { blocks: list });
        out.push(response::<RequestMissingBlocks>(note, answer, blocks));
    }
    for e in [
        ResponseBlocksError::TargetBlockNotOnMainChain,
        ResponseBlocksError::TargetHashNotFound,
        ResponseBlocksError::UnknownLocators,
        ResponseBlocksError::TooManyLocators,
        ResponseBlocksError::FailedToGetBlocks,
        ResponseBlocksError::Other,
    ] {
        out.push(response::<RequestMissingBlocks>("", Err(e), blocks));
    }

    // Later versions may add errors. This one belongs to another request and has a higher number than
    // all of the above.
    let new = Err::<(), _>(ResponseTransactionProofError::TransactionNotFound);
    let new = Ok::<_, InboundRequestError>(new).serialize_to_vec();
    let note = "an error with an unknown number";
    out.extend([
        read_response::<RequestMacroChain>(note, new.clone(), macro_chain),
        read_response::<RequestBlock>(note, new.clone(), one_block),
        read_response::<RequestMissingBlocks>(note, new, blocks),
    ]);
    out
}

/// What comes instead of any response if the network layer refuses a request.
fn network_errors() -> Vec<Value> {
    [
        InboundRequestError::DeSerializationError,
        InboundRequestError::NoReceiver,
        InboundRequestError::SenderFutureDropped,
        InboundRequestError::Timeout,
        InboundRequestError::ExceedsRateLimit,
    ]
    .map(|e| {
        let payload = Err::<(), _>(e).serialize_to_vec();
        json!({"error": variant(&e), "payload": hex::encode(&payload),
            "frame": response_frame(&payload)})
    })
    .to_vec()
}

// Identities and discovery

/// A node's key, and the seed that it is made from.
struct Key {
    seed: [u8; 32],
    pair: Keypair,
}

fn keys(w: &mut World) -> Vec<Key> {
    let seeds = [[0; 32], [0x42; 32], [0xff; 32], w.bytes32(), w.bytes32()];
    seeds
        .map(|seed| Key { seed, pair: Keypair::ed25519_from_bytes(seed).unwrap() })
        .into_iter()
        .collect()
}

fn hex_of_public(key: &PublicKey) -> String {
    hex::encode(key.clone().try_into_ed25519().unwrap().to_bytes())
}

fn identity(key: &Key) -> Value {
    let public = key.pair.public();
    let id = PeerId::from(&public);
    json!({"seed": hex::encode(key.seed), "public_key": hex_of_public(&public),
        "public_key_protobuf": hex::encode(public.encode_protobuf()),
        "peer_id": id.to_string(), "peer_id_bytes": hex::encode(id.to_bytes())})
}

/// The contact of a node, and the seed of the key that signed it.
struct Contact {
    note: &'static str,
    seed: [u8; 32],
    signed: SignedPeerContact,
}

/// Upstream has the validator info as private fields that nothing sets yet, but it reads them from
/// other nodes. They go in by name here, so that their order and encoding are still upstream's.
fn with_validator(contact: PeerContact, address: &Address, signature: &[u8]) -> PeerContact {
    let mut v = json!(contact);
    v["validator_info"] = json!({"validator_address": address,
        "signature": TaggedSignature::<ValidatorRecord<PeerId>, nimiq_keys::KeyPair>::from_bytes(
            signature.to_vec())});
    serde_json::from_value(v).unwrap()
}

fn contacts(w: &World, keys: &[Key]) -> Vec<Contact> {
    let new = |key: &Key, addresses: &[&str], services, time| {
        let addresses: Vec<Multiaddr> = addresses.iter().map(|a| a.parse().unwrap()).collect();
        let contact =
            PeerContact::new(addresses.clone(), key.pair.public(), services, time).unwrap();
        assert_eq!(contact.addresses.len(), addresses.len());
        contact
    };
    let mut out = vec![];
    let mut sign = |note, key: &Key, contact: PeerContact| {
        out.push(Contact { note, seed: key.seed, signed: contact.sign(&key.pair) });
    };

    let light = Services::provided(NodeType::Light);
    sign("a light client", &keys[0], new(&keys[0], &[], light, TIME));

    let full = Services::provided(NodeType::Full) | Services::MEMPOOL;
    let id = PeerId::from(keys[1].pair.public());
    let usual = new(
        &keys[1],
        &[
            "/dns4/seed1.example.com/tcp/443/wss",
            "/dns/seed1.example.com/tcp/443/tls/ws",
            &format!("/dns4/seed1.example.com/tcp/8443/wss/p2p/{id}"),
            "/ip4/203.0.113.7/tcp/8443/ws",
            "/ip6/2001:db8::1/tcp/8443/ws",
        ],
        full,
        TIME - 60,
    );
    sign("a full node", &keys[1], usual.clone());

    let validator = &w.keys[0];
    let history = Services::provided(NodeType::History) | Services::VALIDATOR;
    let contact = new(&keys[2], &["/dns6/v.example.com/tcp/443/wss"], history, TIME - 1);
    let record = ValidatorRecord::new(contact.peer_id(), validator.address.clone(), TIME - 1);
    let signature = validator.signing.tagged_sign(&record);
    let contact = with_validator(contact, &validator.address, signature.as_bytes());
    sign("a validator", &keys[2], contact);

    // Everything that `is_protocol_decodable_by_all_peers` in `network-libp2p/src/utils.rs` allows, apart
    // from the above.
    let garlic64 = format!("/garlic64/{}", "Nimq".repeat(129));
    let others = new(
        &keys[3],
        &[
            "/dnsaddr/example.com/tcp/80/x-parity-ws/%2Fpath%3Fa=b",
            "/dns/example.com/tcp/443/x-parity-wss/%2Fpath",
            "/dns/example.com/tcp/443/tls/sni/other.example.com/http",
            "/dns/example.com/tcp/443/https/p2p-circuit",
            "/dns/example.com/tcp/443/wss/p2p-webrtc-star",
            "/dns/example.com/tcp/443/wss/p2p-websocket-star/p2p-stardust",
            "/ip4/203.0.113.7/ipcidr/24/udp/1/quic/p2p-webrtc-direct",
            "/ip4/203.0.113.7/udp/65535/quic-v1/webtransport/certhash/\
             uEiAkH5a4DPGKUuOBjYw0CgwjvcJCJMD2K_1aluKR_tpevQ",
            "/ip6zone/eth0/ip6/fe80::1/udp/9090/webrtc-direct/webrtc",
            "/ip4/203.0.113.7/sctp/300/udp/301/utp/udt/dccp/302/noise",
            "/unix/socket/memory/18446744073709551615",
            "/onion/aaimaq4ygg2iegci:80",
            "/onion3/vww6ybal4bd7szmgncyruucpgfkqahzddi37ktceo3ah7ngmcopnpyyd:1234",
            "/garlic32/566niximlxdzpanmn4qouucvua3k7neniwss47li5r6ugoertzuq",
            &garlic64,
        ],
        full,
        TIME,
    );
    sign("all other protocols", &keys[3], others);

    let largest = new(&keys[4], &[], Services::from_bits_retain(u32::MAX), u64::MAX);
    let largest = with_validator(largest, &validator.address, &[1, 2, 3]);
    sign("largest numbers, and a validator signature of 3 bytes", &keys[4], largest);

    let mut crowded = usual.clone();
    while crowded.addresses.len() <= PeerContact::MAX_ADDRESSES {
        crowded.addresses.push(usual.addresses[0].clone());
    }
    sign("too many addresses", &keys[1], crowded);

    sign("broken signature", &keys[1], usual);
    let signature = &mut out.last_mut().unwrap().signed.signature;
    let mut bytes = signature.as_bytes().to_vec();
    bytes[40] ^= 1;
    *signature = TaggedSignature::from_bytes(bytes);
    out
}

fn describe_contact(contact: &Contact) -> Value {
    let bytes = contact.signed.serialize_to_vec();
    let signed = SignedPeerContact::deserialize_from_vec(&bytes).unwrap();
    assert_eq!(signed, contact.signed);
    let inner = &signed.inner;
    let info = &json!(inner)["validator_info"];
    let validator = (!info.is_null()).then(|| {
        let address: Address = serde_json::from_value(info["validator_address"].clone()).unwrap();
        let signature: Vec<u8> =
            serde_json::from_value(info["signature"]["signature"].clone()).unwrap();
        json!({"address": address.to_hex(), "signature": hex::encode(signature)})
    });
    json!({"note": contact.note, "seed": hex::encode(contact.seed), "bytes": hex::encode(bytes),
        "addresses": inner.addresses.iter().map(|a| a.to_string()).collect::<Vec<_>>(),
        "public_key": hex_of_public(&inner.public_key), "peer_id": signed.peer_id().to_string(),
        "services": inner.services.bits(), "validator": validator, "timestamp": inner.timestamp(),
        "signed_bytes": hex::encode(inner.message_data()),
        "signature": hex::encode(signed.signature.as_bytes()), "valid": signed.verify()})
}

fn discovery(w: &mut World, contacts: &[Contact]) -> Vec<Value> {
    let mut out = vec![];
    let mut add = |message: DiscoveryMessage, mut v: Value| {
        let payload = message.serialize_to_vec();
        let read = DiscoveryMessage::deserialize_from_vec(&payload).unwrap();
        assert_eq!(read.serialize_to_vec(), payload);
        let mut writer = MessageWriter::new(vec![]);
        finish(writer.send(&message));
        v["type"] = json!(variant(&message));
        v["payload"] = json!(hex::encode(payload));
        v["frame"] = json!(hex::encode(writer.into_inner()));
        out.push(v);
    };
    let genesis_hash = Blake2bHash(w.bytes32());

    for (address, limit, services) in [
        ("/ip4/198.51.100.23/tcp/51234/ws", 64, Services::required(NodeType::Full)),
        ("/dns4/seed1.example.com/tcp/443/wss", 0, Services::empty()),
        ("", u16::MAX, Services::from_bits_retain(u32::MAX)),
    ] {
        let nonce = ChallengeNonce::from(w.bytes32());
        let content = json!({"observed_address": address, "challenge_nonce": nonce,
            "genesis_hash": genesis_hash, "limit": limit, "services": services.bits()});
        let message = DiscoveryMessage::Handshake {
            observed_address: address.parse().unwrap(),
            challenge_nonce: nonce,
            genesis_hash: genesis_hash.clone(),
            limit,
            services,
        };
        add(message, content);
    }

    let signed = |list: &[usize]| list.iter().map(|&i| contacts[i].signed.clone()).collect();
    for (own, update_interval, others) in
        [(0, None, vec![]), (1, Some(60), vec![0, 2, 3, 4]), (2, Some(u64::MAX), vec![1, 6])]
    {
        let nonce = ChallengeNonce::from(w.bytes32());
        let pair = Keypair::ed25519_from_bytes(contacts[own].seed).unwrap();
        let signature = pair.tagged_sign(&nonce);
        assert!(signature.tagged_verify(&nonce, &pair.public()));
        let content = json!({"answered_nonce": nonce,
            "signed_bytes": hex::encode(nonce.message_data()),
            "response_signature": hex::encode(signature.as_bytes()),
            "peer_contact": own, "update_interval": update_interval, "peer_contacts": others});
        let message = DiscoveryMessage::HandshakeAck {
            peer_contact: contacts[own].signed.clone(),
            response_signature: signature,
            update_interval,
            peer_contacts: signed(&others),
        };
        add(message, content);
    }

    for list in [vec![], (0..contacts.len()).collect::<Vec<_>>()] {
        let message = DiscoveryMessage::PeerAddresses { peer_contacts: signed(&list) };
        add(message, json!({"peer_contacts": list}));
    }
    out
}

// Gossip

fn gossip(chain: &Chain) -> Vec<Value> {
    let config = network::config(&chain.elections[0], vec![]).unwrap();
    let empty = MicroBody { equivocation_proofs: vec![], transactions: vec![] };
    [&chain.tail[3], &chain.tail[2], &chain.checkpoint, &chain.elections[1]]
        .map(|block| {
            // Upstream splits whole blocks. The body goes into another message.
            let mut whole = block.clone();
            match &mut whole {
                Block::Macro(b) => b.body = Some(MacroBody::default()),
                Block::Micro(b) => b.body = Some(empty.clone()),
            }
            let data = BlockHeaderMessage::split_block(whole).0.serialize_to_vec();
            let read = Block::from(BlockHeaderMessage::deserialize_from_vec(&data).unwrap());
            assert_eq!(&read, block);
            let message = Message {
                source: None,
                data,
                sequence_number: None,
                topic: IdentTopic::new(BlockHeaderTopic::NAME).hash(),
            };
            json!({"topic": message.topic.as_str(), "data": hex::encode(&message.data),
                "message_id": hex::encode(config.gossipsub.message_id(&message).0),
                "block": describe_block(&read)})
        })
        .to_vec()
}
