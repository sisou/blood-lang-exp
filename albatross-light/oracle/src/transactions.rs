//! Addresses, amounts, keys and transactions: encodings, hashes and checks.

use std::fmt::Debug;

use nimiq_hash::{Blake2bHash, Blake2bHasher, Hash};
use nimiq_keys::{
    Address, AddressParseError, ES256PublicKey, ES256Signature, Ed25519PublicKey, KeyPair,
    PrivateKey, PublicKey, SecureGenerate, Signature,
};
use nimiq_primitives::{coin::Coin, networks::NetworkId, policy::Policy};
use nimiq_serde::{Deserialize, Serialize};
use nimiq_transaction::{SignatureProof, Transaction, TransactionFlags, TransactionFormat};
use nimiq_utils::merkle::Blake2bMerklePath;
use p256::ecdsa::{signature::Signer, SigningKey};
use rand::{rngs::StdRng, RngExt, SeedableRng};
use serde_json::{json, Value};

use crate::world::NETWORK;

pub fn fixtures() -> Value {
    let rng = &mut StdRng::seed_from_u64(60);
    json!({"versions": Policy::max_supported_version(), "addresses": addresses(rng),
        "address_strings": address_strings(), "amounts": amounts(),
        "amount_strings": amount_strings(), "keys": keys(rng), "key_strings": key_strings(),
        "transactions": transactions(rng), "encodings": encodings(rng)})
}

pub fn coin(luna: u64) -> Coin {
    luna.try_into().unwrap()
}

fn or_error<T, E: Debug>(result: Result<T, E>, show: impl Fn(T) -> Value) -> Value {
    match result {
        Ok(value) => show(value),
        Err(error) => json!({"error": format!("{error:?}")}),
    }
}

// Addresses, amounts and keys

fn addresses(rng: &mut StdRng) -> Vec<Value> {
    let known = [
        "4a9119dd20c2969603837b88d3acc1fe5b4d19aa",
        "0000000000000000000000000000000000000000",
        "0000000000000000000000000000000000000001",
        "ffffffffffffffffffffffffffffffffffffffff",
    ];
    let mut all: Vec<_> = known
        .iter()
        .map(|hex| Address::from_hex(hex).unwrap())
        .collect();
    // Some of these have check digits below ten.
    all.extend((0..60).map(|_| Address::from(rng.random::<[u8; 20]>())));
    all.iter()
        .map(|a| json!({"address": a.to_hex(), "text": a.to_user_friendly_address()}))
        .collect()
}

fn address_strings() -> Vec<Value> {
    let good = "NQ14 9A8H KP90 QAB9 C0U3 FE4D 7B61 YRDL S6DA";
    let compact = good.replace(' ', "");
    let mut texts: Vec<String> = vec![
        good.into(),
        compact.clone(),
        format!(" {good} "),
        "N Q149A8HKP90QAB9C0U3FE4D7B61YRDLS6D A".into(),
        "4a9119dd20c2969603837b88d3acc1fe5b4d19aa".into(),
        "4A9119DD20C2969603837B88D3ACC1FE5B4D19AA".into(),
        "0x4a9119dd20c2969603837b88d3acc1fe5b4d19aa".into(),
        "4a9119dd20c2969603837b88d3acc1fe5b4d19".into(),
        good.to_lowercase(),
        compact.replacen("NQ", "nq", 1),
        compact.replacen("NQ", "DE", 1),
        compact.replace("KP90", "KP9O"),
        compact.replace("NQ14", "NQ15"),
        compact.replace("NQ14", "NQ41"),
        // Two characters swapped, one changed, one missing, one more.
        compact.replace("9A8H", "9AH8"),
        compact.replace("S6DA", "S6DB"),
        compact[..35].into(),
        format!("{compact}0"),
        good.replace(' ', "-"),
        good.replace(' ', "\t"),
        good.replace(' ', "\u{a0}"),
        compact.replace("9A8H", "9A8\u{e9}"),
        "".into(),
        "NQ".into(),
    ];
    // Lower case doesn't change the check digits.
    texts.push(format!("NQ{}", compact[2..].to_lowercase()));
    // Letters that are never used, with the right check digits.
    texts.extend(["I", "O", "W", "Z"].map(|c| {
        let with = |digits: u32| compact.replace("149A8H", &format!("{digits:02}9A8{c}"));
        let refused = |text: &String| {
            Address::from_user_friendly_address(text) != Err(AddressParseError::InvalidChecksum)
        };
        (2..=98).map(with).find(refused).unwrap()
    }));
    texts
        .iter()
        .map(|text| {
            let friendly = Address::from_user_friendly_address(text);
            json!({"text": text, "friendly": or_error(friendly, |a| json!(a.to_hex())),
                "any": or_error(Address::from_any_str(text), |a| json!(a.to_hex()))})
        })
        .collect()
}

fn amounts() -> Vec<Value> {
    [
        0,
        1,
        10,
        99_999,
        100_000,
        100_001,
        123_456_789,
        150_000,
        Policy::TOTAL_SUPPLY,
        (1 << 53) - 1,
    ]
    .iter()
    .map(|&luna| {
        json!({"luna": luna, "text": coin(luna).to_string(),
            "bytes": hex::encode(coin(luna).serialize_to_vec())})
    })
    .collect()
}

fn amount_strings() -> Vec<Value> {
    [
        "0",
        "1",
        "1.0",
        "1.5",
        "1.50",
        "0.00001",
        "0.12345",
        "0.123450",
        "0.1234500000",
        "007",
        "90071992547.40991",
        "90071992547.40992",
        "21000000000",
        "0.000001",
        "0.123456",
        "1.",
        ".5",
        "",
        "-1",
        "+1",
        " 1",
        "1 ",
        "1.2.3",
        "1,000.5",
        "NIM",
    ]
    .iter()
    .map(|text| {
        json!({"text": text,
            "luna": text.parse::<Coin>().ok().map(u64::from)})
    })
    .collect()
}

fn keys(rng: &mut StdRng) -> Vec<Value> {
    let mut seeds = vec![[0u8; 32], [0xff; 32]];
    seeds.extend((0..6).map(|_| rng.random::<[u8; 32]>()));
    seeds
        .iter()
        .map(|seed| {
            let key = KeyPair::from(PrivateKey::from_bytes(seed).unwrap());
            json!({"private": key.private.to_hex(), "public": key.public.to_hex(),
                "address": Address::from(&key.public).to_hex()})
        })
        .collect()
}

fn key_strings() -> Vec<Value> {
    let good = "0102030405060708090A0b0c0d0e0f101112131415161718191a1b1c1d1e1f20";
    [
        good.to_string(),
        format!("0x{good}"),
        good[..62].into(),
        format!("{good}21"),
        good.replace('b', "g"),
        format!(" {good}"),
        format!("{good}\n"),
        "".into(),
    ]
    .iter()
    .map(|text| {
        json!({"text": text,
            "private": text.parse::<PrivateKey>().ok().map(|k| k.to_hex())})
    })
    .collect()
}

// Transactions

/// What upstream finds when it checks a transaction for `NETWORK`.
fn result(tx: &Transaction) -> Value {
    let results: Vec<String> = (1..=Policy::max_supported_version())
        .map(|version| match tx.verify(NETWORK, version) {
            Ok(()) => "Ok".into(),
            Err(error) => format!("{error:?}"),
        })
        .collect();
    // No rule for simple transfers depends on the version.
    assert!(results.iter().all(|r| r == &results[0]));
    json!(results[0])
}

fn describe(tx: &Transaction) -> Value {
    let bytes = tx.serialize_to_vec();
    assert_eq!(bytes.len(), tx.serialized_size());
    json!({"sender": tx.sender.to_hex(), "sender_type": tx.sender_type as u8,
        "sender_data": hex::encode(&tx.sender_data), "recipient": tx.recipient.to_hex(),
        "recipient_type": tx.recipient_type as u8, "data": hex::encode(&tx.recipient_data),
        "value": u64::from(tx.value), "fee": u64::from(tx.fee), "start": tx.validity_start_height,
        "network": tx.network_id as u8, "flags": tx.flags.bits(), "proof": hex::encode(&tx.proof),
        "basic": tx.format() == TransactionFormat::Basic,
        "content": hex::encode(tx.serialize_content()),
        "hash": tx.hash::<Blake2bHash>().to_hex(), "bytes": hex::encode(bytes)})
}

fn sample(note: &str, private: Option<&PrivateKey>, tx: &Transaction) -> Value {
    let mut v = describe(tx);
    v["note"] = json!(note);
    v["private"] = json!(private.map(|k| k.to_hex()));
    v["result"] = result(tx);
    v["small_order_key"] = json!(tx.uses_small_order_key());
    // What a node gets is decoded and encoded again before it goes on.
    let again = Transaction::deserialize_all(&tx.serialize_to_vec());
    v["decodes"] = json!(again
        .as_ref()
        .is_ok_and(|t| t.serialize_to_vec() == tx.serialize_to_vec()));
    v
}

/// Signs a transaction as a wallet does.
pub fn sign(key: &KeyPair, tx: &mut Transaction) {
    let signature = key.sign(&tx.serialize_content());
    tx.proof = SignatureProof::from_ed25519(key.public, signature).serialize_to_vec();
}

/// Makes transfers of 1.5 NIM.
pub struct Transfer<'a> {
    pub key: &'a KeyPair,
    pub recipient: Address,
}

impl Transfer<'_> {
    /// One that is changed before it is signed.
    pub fn with(&self, change: impl FnOnce(&mut Transaction)) -> Transaction {
        let mut tx = Transaction::new_basic(
            Address::from(&self.key.public),
            self.recipient.clone(),
            coin(150_000),
            coin(0),
            1000,
            NETWORK,
        );
        change(&mut tx);
        sign(self.key, &mut tx);
        tx
    }

    /// One that is changed after it was signed.
    fn then(&self, change: impl FnOnce(&mut Transaction)) -> Transaction {
        let mut tx = self.with(|_| ());
        change(&mut tx);
        tx
    }
}

/// Everything that a transaction in a block can carry instead of a plain Ed25519 signature. We only
/// have to read these.
pub fn other_proofs(rng: &mut StdRng) -> Vec<(&'static str, Transaction)> {
    let recipient = Address::from(rng.random::<[u8; 20]>());
    let transfer = |sender: Address| {
        Transaction::new_basic(sender, recipient.clone(), coin(7), coin(1), 1000, NETWORK)
    };
    let mut out = vec![];

    // One of three keys signs for an address that is the root of a Merkle tree.
    let keys: Vec<_> = (0..3).map(|_| KeyPair::generate(rng)).collect();
    let mut publics: Vec<_> = keys.iter().map(|k| k.public).collect();
    publics.sort_unstable();
    let path = Blake2bMerklePath::new::<Blake2bHasher, _>(&publics, &keys[0].public);
    let mut tx = transfer(Address::from(path.compute_root(&keys[0].public)));
    let signature = keys[0].sign(&tx.serialize_content());
    let mut proof = SignatureProof::from_ed25519(keys[0].public, signature);
    proof.merkle_path = path;
    tx.proof = proof.serialize_to_vec();
    out.push(("one key of three", tx));

    let key = SigningKey::from_slice(&rng.random::<[u8; 32]>()).unwrap();
    let public =
        ES256PublicKey::from_bytes(key.verifying_key().to_sec1_point(true).as_bytes()).unwrap();
    for (note, data) in [("ES256", ""), ("ES256 with a message", "hello")] {
        let mut tx = transfer(Address::from(&public));
        tx.recipient_data = data.into();
        let signature: p256::ecdsa::Signature = key.sign(&tx.serialize_content());
        let signature = ES256Signature::from_bytes(&signature.to_bytes()).unwrap();
        let signature = Signature::ES256(signature);
        tx.proof =
            SignatureProof::from(PublicKey::ES256(public), signature, None).serialize_to_vec();
        out.push((note, tx));
    }

    // From `primitives/transaction/tests/basic_account_verify.rs`.
    let unhex = |hex: &str| hex::decode(hex).unwrap();
    let public = unhex("02915782665472928bfe72c2869bbbd6bc0c239379d5a150ea5e2b19b205d53659");
    let public = ES256PublicKey::from_bytes(&public).unwrap();
    let signature = unhex(
        "07b917e958f6fafcad747ac95e20ddf1ac63fc5d99bf4516e902e94591641084\
         015ef7ed46034af18512743a0dcbc7a786aae27110b8cbd1cce81b062bd80c6e",
    );
    let proof = SignatureProof::try_from_webauthn(
        PublicKey::ES256(public),
        None,
        Signature::ES256(ES256Signature::from_bytes(&signature).unwrap()),
        &unhex("49960de5880e8c687434170f6476605b8fe4aeb9a28632c7995cf3ba831d97630165019a6c"),
        "{\"type\":\"webauthn.get\",\
         \"challenge\":\"4rk3LpNhR-jlyPRHP-xgniidFviD-pbL1hSyh5Nole8\",\
         \"origin\":\"http://localhost:3000\",\"crossOrigin\":false}",
    )
    .unwrap();
    let mut tx = transfer(Address::from(&public));
    tx.proof = proof.serialize_to_vec();
    out.push(("WebAuthn, signature of something else", tx));
    out
}

fn transactions(rng: &mut StdRng) -> Vec<Value> {
    let key = &KeyPair::generate(rng);
    let private = Some(&key.private);
    let t = &Transfer {
        key,
        recipient: Address::from(rng.random::<[u8; 20]>()),
    };
    let data = |n: usize| move |tx: &mut Transaction| tx.recipient_data = vec![b'x'; n];

    let mut out = vec![];
    // Signed as they are: signing the content with the private key must give the same bytes.
    for (note, tx) in [
        ("no fee", t.with(|_| ())),
        ("fee", t.with(|tx| tx.fee = coin(138))),
        ("1 luna", t.with(|tx| tx.value = coin(1))),
        (
            "all there is",
            t.with(|tx| {
                tx.value = coin(Policy::TOTAL_SUPPLY - 1);
                tx.fee = coin(1);
            }),
        ),
        ("start 0", t.with(|tx| tx.validity_start_height = 0)),
        (
            "last start",
            t.with(|tx| tx.validity_start_height = u32::MAX),
        ),
        (
            "message",
            t.with(|tx| tx.recipient_data = "Zürich ☕".into()),
        ),
        ("message of 1 byte", t.with(data(1))),
        ("message of 64 bytes", t.with(data(64))),
        ("message of 65 bytes", t.with(data(65))),
        ("data of 2112 bytes", t.with(data(2112))),
        ("data of 2113 bytes", t.with(data(2113))),
        ("nothing to send", t.with(|tx| tx.value = coin(0))),
        (
            "more than there is",
            t.with(|tx| tx.value = coin(Policy::TOTAL_SUPPLY + 1)),
        ),
        (
            "more than there is with the fee",
            t.with(|tx| {
                tx.value = coin(Policy::TOTAL_SUPPLY);
                tx.fee = coin(1);
            }),
        ),
        (
            "more than an amount can be with the fee",
            t.with(|tx| {
                tx.value = coin((1 << 53) - 1);
                tx.fee = coin(1);
            }),
        ),
        ("to itself", t.with(|tx| tx.recipient = tx.sender.clone())),
        (
            "test network",
            t.with(|tx| tx.network_id = NetworkId::TestAlbatross),
        ),
        (
            "main network",
            t.with(|tx| tx.network_id = NetworkId::MainAlbatross),
        ),
        ("sender data", t.with(|tx| tx.sender_data = vec![1])),
        (
            "signaling with a value",
            t.with(|tx| tx.flags = TransactionFlags::SIGNALING),
        ),
        (
            "signaling",
            t.with(|tx| {
                tx.flags = TransactionFlags::SIGNALING;
                tx.value = coin(0);
            }),
        ),
        (
            "contract creation",
            t.with(|tx| tx.flags = TransactionFlags::CONTRACT_CREATION),
        ),
    ] {
        out.push(sample(note, private, &tx));
    }

    // Damaged afterwards.
    let other = KeyPair::generate(rng);
    for (note, tx) in [
        ("not signed", t.then(|tx| tx.proof = vec![])),
        ("value changed", t.then(|tx| tx.value = coin(150_001))),
        ("signature damaged", t.then(|tx| tx.proof[60] ^= 1)),
        ("one byte after the proof", t.then(|tx| tx.proof.push(0))),
        (
            "proof too short",
            t.then(|tx| tx.proof.truncate(tx.proof.len() - 1)),
        ),
        ("signed by another key", t.then(|tx| sign(&other, tx))),
        (
            "signature of the hash",
            t.then(|tx| {
                let signature = key.sign(tx.hash::<Blake2bHash>().as_slice());
                tx.proof = SignatureProof::from_ed25519(key.public, signature).serialize_to_vec();
            }),
        ),
    ] {
        out.push(sample(note, None, &tx));
    }

    // Keys of small order, which upstream looks for in a check of their own.
    for (note, first) in [("key 0", 0), ("small-order key", 1)] {
        let mut bytes = [0; 32];
        bytes[0] = first;
        let public = Ed25519PublicKey::from(bytes);
        let mut tx = t.with(|_| ());
        tx.sender = Address::from(&public);
        tx.proof = SignatureProof::from_ed25519(public, Default::default()).serialize_to_vec();
        out.push(sample(note, None, &tx));
    }
    for (note, tx) in other_proofs(rng) {
        out.push(sample(note, None, &tx));
    }
    out
}

/// Damages an encoding. `k` chooses how, and roughly where.
pub fn mutate(rng: &mut StdRng, good: &[u8], k: usize) -> Vec<u8> {
    let mut bytes = good.to_vec();
    let at = match k % 3 {
        0 => rng.random_range(0..30.min(bytes.len())),
        1 => bytes.len() - 1 - rng.random_range(0..75.min(bytes.len())),
        _ => rng.random_range(0..bytes.len()),
    };
    match k % 5 {
        0 | 1 => bytes[at] ^= 1 << rng.random_range(0..8),
        2 => bytes[at] = rng.random(),
        3 => bytes.truncate(at),
        _ => bytes.extend([0, 1, 2]),
    }
    bytes
}

/// What upstream reads in some bytes, and whether it would write them the same way.
fn decoded(bytes: &[u8], note: &str) -> Value {
    match Transaction::deserialize_take(bytes) {
        Ok((tx, rest)) => {
            let used = bytes.len() - rest.len();
            json!({"note": note, "input": hex::encode(bytes), "ok": true, "used": used,
                "canonical": tx.serialize_to_vec() == bytes[..used], "tx": describe(&tx),
                "result": result(&tx)})
        }
        Err(_) => json!({"note": note, "input": hex::encode(bytes), "ok": false}),
    }
}

fn encodings(rng: &mut StdRng) -> Vec<Value> {
    let key = &KeyPair::generate(rng);
    let t = &Transfer {
        key,
        recipient: Address::from(rng.random::<[u8; 20]>()),
    };
    let basic = t.with(|_| ());
    let message = t.with(|tx| tx.recipient_data = b"hello".to_vec());

    let mut out = vec![];
    // The long form of a basic transaction.
    let mut long = vec![1];
    long.extend(basic.sender.serialize_to_vec());
    long.extend([0, 0]);
    long.extend(basic.recipient.serialize_to_vec());
    long.extend([0, 0]);
    long.extend(basic.value.serialize_to_vec());
    long.extend(basic.fee.serialize_to_vec());
    long.extend(basic.validity_start_height.to_be_bytes());
    long.extend([basic.network_id as u8, 0]);
    long.extend(basic.proof.serialize_to_vec());
    out.push(decoded(&long, "basic in the extended format"));
    let mut bytes = basic.serialize_to_vec();
    for flags in [0x20, 0xe0, 2, 0x0f] {
        bytes[1] = flags;
        out.push(decoded(&bytes, "type and flags of the proof"));
    }

    // The same transaction with other flags in its proof, which the hash doesn't cover.
    for flags in [0, 0x20, 0x80, 2] {
        let mut other = message.clone();
        other.proof[0] = flags;
        out.push(decoded(
            &other.serialize_to_vec(),
            "type and flags of a proof in the extended format",
        ));
    }

    let mut samples = vec![basic, message];
    samples.extend(other_proofs(rng).into_iter().map(|(_, tx)| tx));
    for tx in &samples {
        let good = tx.serialize_to_vec();
        for k in 0..30 {
            out.push(decoded(&mutate(rng, &good, k), ""));
        }
    }
    out
}

/// At which block numbers a transaction can go into a block.
pub fn validity(policy: &str) -> Value {
    let window = Policy::transaction_validity_window_blocks();
    let batch = Policy::blocks_per_batch();
    let g = Policy::genesis_block_number();
    let starts = [
        0,
        1,
        batch - 1,
        batch,
        batch + 1,
        g,
        g + 1,
        g + 5 * batch + 7,
        u32::MAX - window,
        u32::MAX - 1,
        u32::MAX,
    ];
    let rows: Vec<_> = starts
        .iter()
        .map(|&start| {
            let tx = Transaction::new_basic(
                Address::default(),
                Address::default(),
                coin(1),
                coin(0),
                start,
                NETWORK,
            );
            let mut numbers = vec![0, 1, u32::MAX - 1, u32::MAX];
            for base in [
                start.saturating_sub(batch),
                start,
                start.saturating_add(window),
            ] {
                numbers.extend([base.saturating_sub(1), base, base.saturating_add(1)]);
            }
            numbers.sort_unstable();
            numbers.dedup();
            json!({"start": start,
                "valid": numbers.iter().filter(|&&n| tx.is_valid_at(n)).collect::<Vec<_>>(),
                "invalid": numbers.iter().filter(|&&n| !tx.is_valid_at(n)).collect::<Vec<_>>()})
        })
        .collect();
    json!({"policy": policy, "window_blocks": window, "blocks_per_batch": batch, "rows": rows})
}
