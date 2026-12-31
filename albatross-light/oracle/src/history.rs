//! Transactions of the past and the proofs for them: encodings and hashes, the trees that they are
//! in, proofs that an old election block is part of the chain, and what nodes answer.

use nimiq_block::{BlockInclusionProof, MacroBlock, MacroHeader};
use nimiq_consensus::messages::{
    RequestBlocksProof, RequestTransactionReceiptsByAddress, RequestTransactionsProof,
};
use nimiq_hash::{Blake2bHash, Hash};
use nimiq_keys::{
    Address, ES256PublicKey, ES256Signature, KeyPair, PublicKey, SecureGenerate, Signature,
};
use nimiq_mmr::{
    mmr::{proof::Proof, MerkleMountainRange},
    store::memory::MemoryStore,
};
use nimiq_primitives::{
    account::AccountType, coin::Coin, networks::NetworkId, policy::Policy, TendermintStep,
};
use nimiq_serde::{Deserialize, Serialize};
use nimiq_transaction::{
    historic_transaction::{
        EquivocationEvent, HistoricTransaction, HistoricTransactionData, JailEvent, PenalizeEvent,
        RewardEvent,
    },
    history_proof::HistoryTreeProof,
    signature_proof::WebauthnExtraFields,
    DoubleProposalLocator, DoubleVoteLocator, EquivocationLocator, ExecutedTransaction,
    ForkLocator, SignatureProof, Transaction, TransactionFlags,
};
use rand::RngExt;
use serde_json::{json, Value};

use crate::{
    lookups,
    messages::describe_request,
    transactions::{coin, sign},
    world::{World, GENESIS_TIME, NETWORK},
};

/// `history.json`, and the chain that its lookups are made on.
pub fn fixtures() -> (Value, Value) {
    let w = &mut World::new(60, 2);
    let transactions = transactions(w);
    let trees = trees(w);
    let proofs = proofs(w);
    let (elections, block_proofs) = block_proofs(w);
    let (lookups, answers, chain) = lookups::fixtures();
    let history = json!({"transactions": transactions, "trees": trees, "proofs": proofs,
        "hops": hops(), "elections": elections, "block_proofs": block_proofs,
        "requests": requests(w), "answers": answers, "lookups": lookups});
    (history, chain)
}

// Transactions

pub fn describe(tx: &HistoricTransaction) -> Value {
    let data = match &tx.data {
        HistoricTransactionData::Basic(executed) => {
            let t = executed.get_raw_transaction();
            json!({"kind": "transaction", "succeeded": executed.succeeded(),
                "sender": t.sender.to_hex(), "sender_type": t.sender_type as u8,
                "sender_data": hex::encode(&t.sender_data),
                "recipient": t.recipient.to_hex(), "recipient_type": t.recipient_type as u8,
                "recipient_data": hex::encode(&t.recipient_data),
                "value": u64::from(t.value), "fee": u64::from(t.fee),
                "validity_start_height": t.validity_start_height, "network": t.network_id as u8,
                "flags": t.flags.bits(), "proof": hex::encode(&t.proof)})
        }
        HistoricTransactionData::Reward(e) => json!({"kind": "reward",
            "validator": e.validator_address.to_hex(), "recipient": e.reward_address.to_hex(),
            "value": u64::from(e.value)}),
        HistoricTransactionData::Penalize(e) => json!({"kind": "penalize",
            "validator": e.validator_address.to_hex(), "slot": e.slot,
            "offense_block": e.offense_event_block}),
        HistoricTransactionData::Jail(e) => json!({"kind": "jail",
            "validator": e.validator_address.to_hex(), "slots": [e.slots.start, e.slots.end],
            "offense_block": e.offense_event_block,
            "new_epoch_slots": e.new_epoch_slot_range.as_ref().map(|r| [r.start, r.end])}),
        HistoricTransactionData::Equivocation(e) => match &e.locator {
            EquivocationLocator::Fork(l) => json!({"kind": "equivocation", "of": "fork",
                "validator": l.validator_address.to_hex(), "offense_block": l.block_number}),
            EquivocationLocator::DoubleProposal(l) => json!({"kind": "equivocation",
                "of": "double_proposal", "validator": l.validator_address.to_hex(),
                "offense_block": l.block_number, "round": l.round}),
            EquivocationLocator::DoubleVote(l) => json!({"kind": "equivocation",
                "of": "double_vote", "validator": l.validator_address.to_hex(),
                "offense_block": l.block_number, "round": l.round, "step": l.step as u8}),
        },
    };
    json!({"network": tx.network_id as u8, "block_number": tx.block_number,
        "block_time": tx.block_time, "data": data})
}

fn encoded(note: &str, tx: &HistoricTransaction) -> Value {
    let bytes = tx.serialize_to_vec();
    let decoded = HistoricTransaction::deserialize_from_vec(&bytes).unwrap();
    assert_eq!(decoded.serialize_to_vec(), bytes);
    json!({"note": note, "bytes": hex::encode(bytes), "hash": tx.tx_hash().to_hex(),
        "leaf": leaf_hash(tx).to_hex(), "content": describe(tx)})
}

/// The hash that the tree has for an entry.
fn leaf_hash(tx: &HistoricTransaction) -> Blake2bHash {
    nimiq_mmr::hash::Hash::<Blake2bHash>::hash(tx, 1)
}

fn address(w: &mut World) -> Address {
    Address(w.rng.random())
}

/// Something that happened in a block.
pub fn in_block(number: u32, data: HistoricTransactionData) -> HistoricTransaction {
    let time = GENESIS_TIME + 1000 * u64::from(number);
    HistoricTransaction {
        network_id: NETWORK,
        block_number: number,
        block_time: time,
        data,
    }
}

fn payment(w: &mut World, number: u32) -> Transaction {
    let key = KeyPair::generate(&mut w.rng);
    let (value, fee) = (
        w.rng.random_range(1..1u64 << 45),
        w.rng.random_range(0..500),
    );
    let recipient = address(w);
    let mut tx = Transaction::new_basic(
        Address::from(&key.public),
        recipient,
        coin(value),
        coin(fee),
        number,
        NETWORK,
    );
    sign(&key, &mut tx);
    tx
}

fn basic(tx: Transaction) -> HistoricTransactionData {
    HistoricTransactionData::Basic(ExecutedTransaction::Ok(tx))
}

fn transactions(w: &mut World) -> Vec<Value> {
    let mut out = vec![];
    let mut add = |note: &str, number, data| out.push(encoded(note, &in_block(number, data)));

    let tx = payment(w, 201);
    add("a payment", 203, basic(tx.clone()));
    add(
        "the same payment, but it failed",
        203,
        HistoricTransactionData::Basic(ExecutedTransaction::Err(tx.clone())),
    );

    let key = KeyPair::generate(&mut w.rng);
    let mut message = tx.clone();
    message.sender = Address::from(&key.public);
    message.recipient_data = b"a message".to_vec();
    sign(&key, &mut message);
    add("a payment with a message", 204, basic(message.clone()));

    let mut long = message.clone();
    long.recipient_data = vec![0x61; 64];
    long.value = coin(Coin::MAX_SAFE_VALUE);
    long.validity_start_height = u32::MAX;
    sign(&key, &mut long);
    add("high numbers", u32::MAX, basic(long));

    let mut stake = message.clone();
    stake.recipient = Policy::STAKING_CONTRACT_ADDRESS;
    stake.recipient_type = AccountType::Staking;
    stake.recipient_data = [vec![6], address(w).serialize_to_vec(), vec![1; 98]].concat();
    sign(&key, &mut stake);
    add("to the staking contract", 205, basic(stake.clone()));
    stake.value = Coin::ZERO;
    stake.flags = TransactionFlags::SIGNALING;
    sign(&key, &mut stake);
    add("a signalling transaction", 205, basic(stake.clone()));
    let mut unstake = tx.clone();
    unstake.sender = Policy::STAKING_CONTRACT_ADDRESS;
    unstake.sender_type = AccountType::Staking;
    unstake.sender_data = vec![1];
    sign(&key, &mut unstake);
    add("from the staking contract", 205, basic(unstake));
    let contract = Transaction::new_contract_creation(
        message.sender.clone(),
        AccountType::Basic,
        vec![],
        AccountType::Vesting,
        [address(w).serialize_to_vec(), vec![0, 0, 0, 0, 0, 1, 2, 3]].concat(),
        coin(100),
        coin(0),
        205,
        NETWORK,
    );
    add(
        "a new vesting contract, without a proof",
        205,
        basic(contract),
    );

    // Other kinds of signatures in the short format. Nothing here checks them.
    let public = "036b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296";
    let public = ES256PublicKey::from_bytes(&hex::decode(public).unwrap()).unwrap();
    let mut es256 = tx.clone();
    es256.sender = Address::from(&public);
    let mut bytes = [0x11; 64];
    bytes[32..].fill(0x22);
    let signature = ES256Signature::from_bytes(&bytes).unwrap();
    let proof = SignatureProof::from(PublicKey::ES256(public), Signature::ES256(signature), None);
    es256.proof = proof.serialize_to_vec();
    add("signed with ES256", 206, basic(es256.clone()));
    let web = |cross: bool| WebauthnExtraFields {
        origin_json_str: "https://example.com".into(),
        has_cross_origin_field: cross,
        client_data_extra_json: if cross { "".into() } else { ",\"a\":1".into() },
        authenticator_data_suffix: vec![1, 0, 0, 0, 7],
    };
    es256.proof = SignatureProof {
        webauthn_fields: Some(web(true)),
        ..proof
    }
    .serialize_to_vec();
    add("signed with ES256 by a browser", 206, basic(es256));
    let mut ed = tx.clone();
    let proof = SignatureProof::deserialize_all(&ed.proof).unwrap();
    ed.proof = SignatureProof {
        webauthn_fields: Some(web(false)),
        ..proof
    }
    .serialize_to_vec();
    add("signed with Ed25519 by a browser", 206, basic(ed));
    let mut wrong = tx.clone();
    wrong.sender = address(w);
    add(
        "a sender that does not belong to the key",
        206,
        basic(wrong),
    );

    let (validator, recipient) = (address(w), address(w));
    let reward = |value| RewardEvent {
        validator_address: validator.clone(),
        reward_address: recipient.clone(),
        value: coin(value),
    };
    add(
        "a reward",
        264,
        HistoricTransactionData::Reward(reward(123_456_789)),
    );
    add(
        "the same reward a batch later",
        296,
        HistoricTransactionData::Reward(reward(123_456_789)),
    );
    add(
        "a burned reward",
        264,
        HistoricTransactionData::Reward(RewardEvent {
            validator_address: Address::burn_address(),
            reward_address: Address::burn_address(),
            value: coin(5),
        }),
    );
    add(
        "a penalty",
        270,
        HistoricTransactionData::Penalize(PenalizeEvent {
            validator_address: validator.clone(),
            slot: 511,
            offense_event_block: 270,
        }),
    );
    for (note, range) in [
        ("jail", None),
        ("jail, slots in the new epoch", Some(300..512)),
    ] {
        add(
            note,
            330,
            HistoricTransactionData::Jail(JailEvent {
                validator_address: validator.clone(),
                slots: 100..228,
                offense_event_block: 325,
                new_epoch_slot_range: range,
            }),
        );
    }
    let fork = ForkLocator {
        validator_address: validator.clone(),
        block_number: 325,
    };
    let double_proposal = DoubleProposalLocator {
        validator_address: validator.clone(),
        block_number: 328,
        round: 3,
    };
    let double_vote = DoubleVoteLocator {
        validator_address: validator.clone(),
        block_number: 328,
        round: 200,
        step: TendermintStep::PreCommit,
    };
    for (number, locator) in [
        (330, fork.clone().into()),
        (331, fork.into()),
        (330, double_proposal.into()),
        (330, double_vote.into()),
    ] {
        let event = EquivocationEvent { locator };
        add(
            "equivocation",
            number,
            HistoricTransactionData::Equivocation(event),
        );
    }
    out.extend(
        pow_transactions(w)
            .iter()
            .map(|tx| encoded("from before genesis", tx)),
    );
    out
}

/// What could come from the time before the genesis block. The network, and with it the hash, is
/// that of the old chain, and signatures have an older format.
pub fn pow_transactions(w: &mut World) -> Vec<HistoricTransaction> {
    // 127 would be the number of an election block if it came after genesis.
    [7, 100, 127, 199, 199]
        .into_iter()
        .enumerate()
        .map(|(i, number)| {
            let key = KeyPair::generate(&mut w.rng);
            let recipient = address(w);
            let mut tx = Transaction::new_basic(
                Address::from(&key.public),
                recipient.clone(),
                coin(1000 + i as u64),
                coin(1),
                number,
                NetworkId::Test,
            );
            if i == 1 {
                tx.recipient_data = b"old".to_vec();
            }
            let signature = key.sign(&tx.serialize_content());
            tx.proof = [
                key.public.serialize_to_vec(),
                vec![0],
                signature.serialize_to_vec(),
            ]
            .concat();
            let data = if i == 4 {
                HistoricTransactionData::Reward(RewardEvent {
                    validator_address: Address::burn_address(),
                    reward_address: recipient,
                    value: coin(500_000),
                })
            } else {
                basic(tx)
            };
            HistoricTransaction {
                network_id: NetworkId::Test,
                block_number: number,
                block_time: GENESIS_TIME - 1_000_000 + 1000 * u64::from(number),
                data,
            }
        })
        .collect()
}

// Trees

type Tree = MerkleMountainRange<Blake2bHash, MemoryStore<Blake2bHash>>;

fn some_history(w: &mut World, count: usize) -> Vec<HistoricTransaction> {
    (0..count)
        .map(|i| {
            let number = 201 + i as u32 / 3;
            let data = if i % 5 == 0 {
                basic(payment(w, number))
            } else {
                HistoricTransactionData::Reward(RewardEvent {
                    validator_address: address(w),
                    reward_address: address(w),
                    value: coin(i as u64),
                })
            };
            in_block(number, data)
        })
        .collect()
}

pub fn tree(history: &[HistoricTransaction]) -> Tree {
    let mut tree = Tree::new(MemoryStore::new());
    for tx in history {
        tree.push(tx).unwrap();
    }
    tree
}

/// The leaves of a tree, and [leaves, nodes, root] after each.
fn trees(w: &mut World) -> Value {
    let history = some_history(w, 40);
    let mut tree = Tree::new(MemoryStore::new());
    let mut rows = vec![json!([0, 0, tree.get_root().unwrap().to_hex()])];
    for tx in &history {
        tree.push(tx).unwrap();
        rows.push(json!([
            tree.num_leaves(),
            tree.len(),
            tree.get_root().unwrap().to_hex()
        ]));
    }
    json!({"leaves": history.iter().map(|tx| leaf_hash(tx).to_hex()).collect::<Vec<_>>(),
        "roots": rows})
}

fn prove(
    tree: &Tree,
    history: &[HistoricTransaction],
    positions: &[usize],
    size: Option<usize>,
) -> HistoryTreeProof {
    HistoryTreeProof {
        proof: tree.prove(positions, size).unwrap(),
        positions: positions.to_vec(),
        history: positions.iter().map(|&i| history[i].clone()).collect(),
    }
}

/// A value as somebody reads who gets it. Unlike a clone, it doesn't remember its hash.
pub fn copy<T: Serialize + Deserialize>(v: &T) -> T {
    T::deserialize_from_vec(&v.serialize_to_vec()).unwrap()
}

/// A proof and what upstream makes of it: `result` is null where the proof is malformed, and false
/// where it leads to another root.
fn checked(note: &str, root: &Blake2bHash, proof: &HistoryTreeProof) -> Value {
    json!({"note": note, "root": root.to_hex(), "size": proof.proof.mmr_size,
        "positions": proof.positions,
        "nodes": proof.proof.nodes.iter().map(|n| n.to_hex()).collect::<Vec<_>>(),
        "bytes": hex::encode(proof.serialize_to_vec()), "result": proof.verify(root.clone())})
}

fn proofs(w: &mut World) -> Vec<Value> {
    let history = some_history(w, 45);
    let mut out = vec![];

    for count in [1, 2, 3, 4, 5, 6, 7, 8, 11] {
        let tree = tree(&history[..count]);
        let root = tree.get_root().unwrap();
        for i in 0..count {
            let note = format!("leaf {i} of {count}");
            out.push(checked(&note, &root, &prove(&tree, &history, &[i], None)));
        }
    }
    for count in [2, 3, 7, 21, 32, 45] {
        let tree = tree(&history[..count]);
        let root = tree.get_root().unwrap();
        let mut some: Vec<_> = (0..count)
            .filter(|_| w.rng.random_range(0..3) == 0)
            .collect();
        some.push(count - 1);
        some.dedup();
        let backward: Vec<_> = some.iter().rev().copied().collect();
        for positions in [some, backward, (0..count).collect()] {
            let note = format!("{} leaves of {count}", positions.len());
            out.push(checked(
                &note,
                &root,
                &prove(&tree, &history, &positions, None),
            ));
        }
    }

    // The tree has grown since the block that the proof is for.
    let all = tree(&history);
    for count in [1, 3, 12, 31] {
        let before = tree(&history[..count]);
        let proof = prove(&all, &history, &[count / 2], Some(before.len()));
        let note = format!("a tree of 45 as it was with {count} leaves");
        out.push(checked(&note, &before.get_root().unwrap(), &proof));
    }

    // Eleven leaves have peaks above 8, 2 and 1 leaves.
    let eleven = tree(&history[..11]);
    let root = eleven.get_root().unwrap();
    let good = prove(&eleven, &history, &[2, 5], None);
    let mut bad = |note: &str, change: &dyn Fn(&mut HistoryTreeProof)| {
        let mut proof = copy(&good);
        change(&mut proof);
        out.push(checked(note, &root, &proof));
    };
    bad("untouched", &|_| ());
    bad("another block number", &|p| p.history[0].block_number += 1);
    bad("another time", &|p| p.history[0].block_time += 1);
    bad("another network", &|p| {
        p.history[0].network_id = NetworkId::TestAlbatross
    });
    bad("another transaction", &|p| {
        p.history[0] = history[12].clone()
    });
    bad("another value", &|p| {
        let HistoricTransactionData::Reward(e) = &mut p.history[0].data else {
            panic!()
        };
        e.value = coin(1_000_000);
    });
    bad("failed instead of succeeded", &|p| {
        let HistoricTransactionData::Basic(tx) = &mut p.history[1].data else {
            panic!()
        };
        *tx = ExecutedTransaction::Err(tx.get_raw_transaction().clone());
    });
    bad("another signature", &|p| {
        let HistoricTransactionData::Basic(ExecutedTransaction::Ok(tx)) = &mut p.history[1].data
        else {
            panic!()
        };
        *tx.proof.last_mut().unwrap() ^= 1;
    });
    bad("transactions swapped", &|p| p.history.swap(0, 1));
    bad("both swapped", &|p| {
        p.history.swap(0, 1);
        p.positions.swap(0, 1);
    });
    bad("another position", &|p| p.positions[0] = 3);
    bad("the same position twice", &|p| p.positions[1] = 2);
    bad("a position twice, with a false transaction", &|p| {
        p.positions.push(5);
        p.history.push(history[12].clone());
    });
    bad("a position after the last leaf", &|p| p.positions[1] = 11);
    bad("a position as high as the number of nodes", &|p| {
        p.positions[1] = 19
    });
    for position in [u32::MAX as usize, usize::MAX / 2 + 1, usize::MAX] {
        bad("a high position", &|p| p.positions[1] = position);
    }
    bad("a transaction without a position", &|p| {
        p.history.push(history[1].clone())
    });
    bad("a position without a transaction", &|p| p.positions.push(6));
    bad("no transactions", &|p| {
        p.positions.clear();
        p.history.clear();
    });
    bad("a node missing", &|p| {
        p.proof.nodes.pop();
    });
    bad("the first node missing", &|p| {
        p.proof.nodes.remove(0);
    });
    bad("no nodes", &|p| p.proof.nodes.clear());
    bad("a node too many", &|p| {
        p.proof.nodes.push(Blake2bHash([7; 32]))
    });
    bad("a false node", &|p| p.proof.nodes[1].0[31] ^= 1);
    bad("nodes swapped", &|p| p.proof.nodes.swap(0, 1));
    bad("the peaks to the right one by one", &|p| {
        p.proof.nodes.pop();
        p.proof
            .nodes
            .extend([eleven.get(17).unwrap(), eleven.get(18).unwrap()]);
    });
    for size in [
        0,
        1,
        3,
        11,
        15,
        16,
        18,
        20,
        22,
        31,
        usize::MAX / 2,
        usize::MAX / 2 + 1,
        usize::MAX,
    ] {
        bad("another number of nodes", &|p| p.proof.mmr_size = size);
    }
    let one = tree(&history[..1]);
    let mut proof = prove(&one, &history, &[0], None);
    proof.proof.nodes.push(Blake2bHash([7; 32]));
    out.push(checked(
        "a tree of one leaf and a node too many",
        &one.get_root().unwrap(),
        &proof,
    ));

    let proof = Proof {
        mmr_size: 19,
        nodes: vec![root.clone()],
    };
    let nothing = HistoryTreeProof {
        proof,
        positions: vec![],
        history: vec![],
    };
    out.push(checked("nothing but the root", &root, &nothing));
    out.push(checked(
        "against another root",
        &all.get_root().unwrap(),
        &good,
    ));
    out
}

// Election blocks

/// Which election blocks prove an older one:
/// [the last epoch, [[an older epoch, the epochs of the blocks that prove it], ..]].
fn hops() -> Vec<Value> {
    let number = |epoch: u32| Policy::genesis_block_number() + epoch * Policy::blocks_per_epoch();
    let row = |latest: u32, targets: &[u32]| {
        let rows: Vec<_> = targets
            .iter()
            .map(|&target| {
                let hops = BlockInclusionProof::get_interlink_hops(number(target), number(latest));
                json!([
                    target,
                    hops.into_iter().map(Policy::epoch_at).collect::<Vec<_>>()
                ])
            })
            .collect();
        json!([latest, rows])
    };
    let mut out: Vec<_> = (1..=33)
        .map(|latest| row(latest, &(0..=latest).collect::<Vec<_>>()))
        .collect();
    out.push(row(
        408,
        &[0, 1, 2, 255, 256, 257, 300, 383, 384, 401, 406, 407, 408],
    ));
    out.push(row(19435, &[1, 100, 8191, 16384, 16385, 19433, 19434]));
    out
}

/// `result` is what upstream finds. `linked` tells whether the blocks lead from hash to hash from
/// the last election block to the older one, if they are taken in the order in which they come.
fn block_proof(
    note: &str,
    head: &MacroBlock,
    target: &MacroBlock,
    blocks: &[&MacroBlock],
) -> Value {
    let proof = BlockInclusionProof {
        proof: blocks.iter().map(|&b| b.clone()).collect(),
    };
    let mut known = vec![];
    let learn = |block: &MacroBlock, known: &mut Vec<Blake2bHash>| {
        known.push(block.header.parent_election_hash.clone());
        known.extend(block.header.interlink.iter().flatten().cloned());
    };
    learn(head, &mut known);
    for block in &proof.proof {
        if block.is_election() && known.contains(&block.hash()) {
            learn(block, &mut known);
        }
    }
    json!({"note": note, "head": head.epoch_number(),
        "target": hex::encode(target.serialize_to_vec()),
        "proof": hex::encode(proof.serialize_to_vec()),
        "result": proof.is_block_proven(head, target),
        "linked": target.is_election() && known.contains(&target.hash())})
}

/// The election blocks of 24 epochs, and proofs with them.
fn block_proofs(w: &mut World) -> (Vec<Value>, Vec<Value>) {
    let validators = w.set(&[(0, 300), (1, 212)]);
    let genesis = w.genesis(validators.clone(), 1).unwrap_macro();
    let mut blocks = vec![genesis];
    for epoch in 1..=24u32 {
        let parent = blocks.last().unwrap();
        let header = MacroHeader {
            network: NETWORK,
            version: if epoch < 12 { 1 } else { 2 },
            block_number: Policy::election_block_of(epoch).unwrap(),
            timestamp: GENESIS_TIME + 1000 * u64::from(epoch),
            parent_hash: Blake2bHash(w.rng.random()),
            parent_election_hash: parent.hash(),
            interlink: Some(parent.get_next_interlink().unwrap()),
            history_root: Blake2bHash(w.rng.random()),
            validators: Some(validators.clone()),
            ..Default::default()
        };
        blocks.push(MacroBlock {
            header,
            body: None,
            justification: None,
        });
    }
    let b = |epoch: usize| &blocks[epoch];
    let of = |head: u32, target: u32| {
        let number = |epoch| Policy::election_block_of(epoch).unwrap();
        BlockInclusionProof::get_interlink_hops(number(target), number(head))
            .into_iter()
            .map(|n| &blocks[Policy::epoch_at(n) as usize])
            .collect::<Vec<_>>()
    };

    let mut out = vec![];
    for (head, target) in [
        (1, 0),
        (2, 0),
        (2, 1),
        (3, 1),
        (4, 1),
        (10, 8),
        (10, 9),
        (22, 1),
        (22, 2),
        (24, 7),
        (24, 13),
    ] {
        let note = format!("block {target} of {head}");
        out.push(block_proof(
            &note,
            b(head),
            b(target),
            &of(head as u32, target as u32),
        ));
    }
    let mut forged = b(1).clone();
    forged.header.history_root = "forged".hash();
    let mut hop = b(4).clone();
    hop.header.interlink.as_mut().unwrap().push(forged.hash());
    let mut checkpoint = b(4).clone();
    checkpoint.header.interlink = None;
    let mut early = b(1).clone();
    early.header.block_number -= Policy::blocks_per_batch();
    let (h, t) = (b(22), b(1));
    out.extend([
        block_proof("blocks in another order", h, t, &[b(2), b(16), b(4), b(8)]),
        block_proof("a block too many", h, t, &[b(16), b(12), b(8), b(4), b(2)]),
        block_proof("a block twice", h, t, &[b(16), b(8), b(8), b(4), b(2)]),
        block_proof("the first block missing", h, t, &[b(8), b(4), b(2)]),
        block_proof("a block missing", h, t, &[b(16), b(8), b(2)]),
        block_proof("the last block missing", h, t, &[b(16), b(8), b(4)]),
        block_proof("no blocks", h, t, &[]),
        block_proof(
            "another block instead of one",
            h,
            t,
            &[b(17), b(8), b(4), b(2)],
        ),
        block_proof(
            "a longer way",
            h,
            t,
            &[b(20), b(16), b(12), b(8), b(6), b(4), b(3), b(2)],
        ),
        block_proof("a false block", h, &forged, &of(22, 1)),
        block_proof(
            "a false block and one that names it",
            h,
            &forged,
            &[b(16), b(8), &hop],
        ),
        block_proof(
            "a false block, named by a second one with the same number",
            h,
            &forged,
            &[b(16), b(8), b(4), &hop, b(2)],
        ),
        block_proof(
            "a false block before the right one",
            h,
            t,
            &[b(16), b(8), &hop, b(4), b(2)],
        ),
        block_proof(
            "a block without an interlink",
            h,
            t,
            &[b(16), b(8), &checkpoint, b(2)],
        ),
        block_proof("not an election block", h, &early, &of(22, 1)),
        block_proof("the last block itself", h, h, &[]),
        block_proof("a later block", h, b(23), &[]),
        block_proof("blocks that aren't needed", b(10), b(8), &[b(4)]),
        block_proof("a false block that needs none", b(10), &forged, &[]),
    ]);
    let blocks = blocks
        .iter()
        .map(|b| json!(hex::encode(b.serialize_to_vec())))
        .collect();
    (blocks, out)
}

/// Requests for proofs and receipts.
fn requests(w: &mut World) -> Vec<Value> {
    let mut hashes = |n| {
        (0..n)
            .map(|_| Blake2bHash(w.rng.random()))
            .collect::<Vec<_>>()
    };
    let mut out = vec![];
    for (n, block_number) in [(1, None), (1, Some(200)), (3, Some(u32::MAX))] {
        out.push(describe_request(&RequestTransactionsProof {
            hashes: hashes(n),
            block_number,
        }));
    }
    let start = hashes(1).pop();
    let address = address(w);
    for (max, start_at) in [(None, None), (Some(1), None), (Some(500), start)] {
        let address = address.clone();
        out.push(describe_request(&RequestTransactionReceiptsByAddress {
            address,
            max,
            start_at,
        }));
    }
    for blocks in [vec![328], vec![328, 456, 3_032_010]] {
        out.push(describe_request(&RequestBlocksProof {
            election_head: 1096,
            blocks,
        }));
    }
    out
}
