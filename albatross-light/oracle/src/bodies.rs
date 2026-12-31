//! The bodies of micro blocks: encodings, hashes, and whether they fit the blocks that they are in.

use nimiq_block::{
    Block, DoubleProposalProof, DoubleVoteProof, EquivocationProof, ForkProof, MacroHeader,
    MicroBody, MicroHeader, MicroJustification,
};
use nimiq_bls::SigHash;
use nimiq_hash::{Blake2bHash, Blake2sHash, Hash};
use nimiq_keys::{Address, KeyPair, SecureGenerate};
use nimiq_primitives::{
    account::AccountType, policy::Policy, TendermintIdentifier, TendermintProposal, TendermintStep,
    TendermintVote,
};
use nimiq_serde::{Deserialize, Serialize};
use nimiq_transaction::{ExecutedTransaction, Transaction};
use rand::{rngs::StdRng, RngExt, SeedableRng};
use serde_json::{json, Value};

use crate::{
    recorder::{hex_of, Recorder},
    transactions::{coin, mutate, other_proofs, Transfer},
    world::{Opts, World, NETWORK, NOW},
};

/// Bodies on their own, and in blocks whose headers name them.
pub fn fixtures() -> Value {
    let w = &mut World::new(61, 5);
    let set = w.set(&[(0, 200), (1, 1), (2, 111), (3, 200)]);
    let genesis = w.genesis(set, 1);
    let recorder = Recorder::new(NETWORK, &genesis, NOW);
    let light = recorder.light.read();
    let number = genesis.block_number() + 1;

    let rng = &mut StdRng::seed_from_u64(62);
    let key = &KeyPair::generate(rng);
    let t = &Transfer {
        key,
        recipient: Address::from(rng.random::<[u8; 20]>()),
    };
    let ok = |change: fn(&mut Transaction)| {
        ExecutedTransaction::Ok(t.with(|tx| {
            tx.validity_start_height = 201;
            change(tx);
        }))
    };
    let failed = ExecutedTransaction::Err(t.with(|tx| {
        tx.validity_start_height = 201;
        tx.value = coin(5);
    }));
    let plain = ok(|_| ());
    let message = ok(|tx| tx.recipient_data = b"hello".to_vec());
    let staking = ok(|tx| {
        // Not a real one. Only its form and size matter.
        tx.recipient = Policy::STAKING_CONTRACT_ADDRESS;
        tx.recipient_type = AccountType::Staking;
        tx.recipient_data = vec![0xab; 300];
    });
    let mut kinds = vec![plain.clone(), message.clone(), staking, failed.clone()];
    kinds.extend(
        other_proofs(rng)
            .into_iter()
            .map(|(_, tx)| ExecutedTransaction::Ok(tx)),
    );
    // Each needs 139 bytes, and one for the result.
    let many = |n: u64| -> Vec<_> {
        (0..n)
            .map(|i| {
                ExecutedTransaction::Ok(t.with(|tx| {
                    tx.validity_start_height = 201;
                    tx.value = coin(1 + i);
                }))
            })
            .collect()
    };
    let proofs = vec![
        fork_proof(w, number),
        double_proposal(w, 232),
        double_vote(w, 232),
    ];

    let body = |equivocation_proofs: &[EquivocationProof],
                transactions: Vec<ExecutedTransaction>| {
        MicroBody {
            equivocation_proofs: equivocation_proofs.to_vec(),
            transactions,
        }
    };
    let mut all = vec![
        ("empty", body(&[], vec![])),
        ("a transfer", body(&[], vec![plain.clone()])),
        (
            "a failed one",
            body(&[], vec![plain.clone(), failed.clone()]),
        ),
        ("many kinds", body(&[], kinds)),
        (
            "the same twice",
            body(&[], vec![plain.clone(), message, plain.clone()]),
        ),
        ("200 transfers", body(&[], many(200))),
        ("the most that fits", body(&[], many(714))),
        ("too large", body(&[], many(715))),
    ];
    for (i, note) in ["a fork", "a double proposal", "a double vote"]
        .into_iter()
        .enumerate()
    {
        all.push((note, body(&proofs[i..i + 1], vec![plain.clone()])));
    }
    let mut sorted = proofs;
    sorted.sort_by_key(|p| p.sort_key());
    all.push(("all proofs", body(&sorted, vec![plain.clone(), failed])));

    let mut blocks = vec![];
    let mut push = |note: &str, block: &Block| {
        let result = match block.verify(NETWORK, NOW) {
            Ok(()) => "Ok".into(),
            Err(error) => format!("{error:?}"),
        };
        let case = json!({"note": note, "block": hex_of(block), "hash": block.hash().to_hex(),
            "number": block.block_number(), "body_root": block.body_root().to_hex(),
            "result": result});
        blocks.push(case);
    };
    for (note, body) in all.iter().filter(|(_, b)| b.transactions.len() < 100) {
        let root: Blake2sHash = body.hash();
        for matching in [true, false] {
            let mut block = w.micro(
                &light,
                &genesis,
                Opts {
                    micro: Some(&|h| {
                        if matching {
                            h.body_root = root.clone();
                        }
                    }),
                    ..Default::default()
                },
            );
            block.unwrap_micro_ref_mut().body = Some(body.clone());
            push(note, &block);
        }
    }
    for (note, body) in [
        ("a skip block", &all[0].1),
        ("a skip block with a transfer", &all[1].1),
    ] {
        let root: Blake2sHash = body.hash();
        let mut block = w.skip(
            &light,
            &genesis,
            Opts {
                micro: Some(&|h| h.body_root = root.clone()),
                ..Default::default()
            },
        );
        assert!(matches!(&block, Block::Micro(b)
            if matches!(b.justification, Some(MicroJustification::Skip(_)))));
        block.unwrap_micro_ref_mut().body = Some(body.clone());
        push(note, &block);
    }

    let mut mutated = vec![];
    for (_, body) in all.iter().filter(|(_, b)| b.transactions.len() < 100) {
        let good = body.serialize_to_vec();
        for k in 0..25 {
            let bytes = mutate(rng, &good, k);
            mutated.push(match MicroBody::deserialize_take(&bytes) {
                Ok((body, rest)) => {
                    let used = bytes.len() - rest.len();
                    json!({"input": hex::encode(&bytes), "ok": true, "used": used,
                        "canonical": body.serialize_to_vec() == bytes[..used],
                        "root": body.hash::<Blake2sHash>().to_hex(),
                        "transactions": body.transactions.iter()
                            .map(|t| json!([t.raw_tx_hash().to_hex(), t.succeeded()]))
                            .collect::<Vec<_>>()})
                }
                Err(_) => json!({"input": hex::encode(&bytes), "ok": false}),
            });
        }
    }
    let all: Vec<_> = all
        .iter()
        .map(|(note, body)| {
            if body.transactions.len() >= 700 {
                // These two are only here for their size.
                return json!({"note": note, "count": body.transactions.len(),
                    "size": body.serialized_size(), "root": body.hash::<Blake2sHash>().to_hex()});
            }
            let mut v = describe(body);
            v["note"] = json!(note);
            v
        })
        .collect();
    json!({"max_size": Policy::MAX_SIZE_MICRO_BODY, "bodies": all, "blocks": blocks,
        "mutated": mutated})
}

fn fork_proof(w: &mut World, number: u32) -> EquivocationProof {
    let header = |w: &mut World| MicroHeader {
        network: NETWORK,
        version: 1,
        block_number: number,
        timestamp: NOW,
        parent_hash: Blake2bHash(w.bytes32()),
        extra_data: vec![7; 5],
        state_root: Blake2bHash(w.bytes32()),
        ..Default::default()
    };
    let (a, b) = (header(w), header(w));
    let key = &w.keys[0];
    let sign = |h: &MicroHeader| key.signing.sign(h.hash().as_slice());
    let (x, y) = (sign(&a), sign(&b));
    ForkProof::new(key.address.clone(), a, x, b, y).into()
}

fn double_proposal(w: &mut World, number: u32) -> EquivocationProof {
    let proposal = |w: &mut World, valid_round| TendermintProposal {
        proposal: MacroHeader {
            network: NETWORK,
            version: 1,
            block_number: number,
            round: 1,
            timestamp: NOW,
            parent_hash: Blake2bHash(w.bytes32()),
            next_batch_initial_punished_set: [3, 200].into_iter().collect(),
            ..Default::default()
        },
        round: 1,
        valid_round,
    };
    let (a, b) = (proposal(w, None), proposal(w, Some(300)));
    let key = &w.keys[1];
    let sign = |p: &TendermintProposal<MacroHeader>| key.signing.sign(p.hash().as_slice());
    let (x, y) = (sign(&a), sign(&b));
    DoubleProposalProof::new(key.address.clone(), a, x, b, y).into()
}

fn double_vote(w: &mut World, number: u32) -> EquivocationProof {
    let set = w.set(&[(0, 200), (1, 1), (2, 111), (3, 200)]);
    let id = TendermintIdentifier {
        network: NETWORK,
        block_number: number,
        round_number: 1,
        step: TendermintStep::PreVote,
    };
    let mut vote = |proposal_hash: Option<Blake2sHash>| {
        let hash: SigHash = TendermintVote {
            proposal_hash: proposal_hash.clone(),
            id: id.clone(),
        }
        .hash();
        let signers = w.quorum();
        (proposal_hash, w.aggregate(&set, &signers, &hash), signers)
    };
    let (a, b) = (vote(None), vote(Some(Blake2sHash([9; 32]))));
    let address = w.keys[0].address.clone();
    DoubleVoteProof::new(id, address, a.0, a.1, a.2, b.0, b.1, b.2).into()
}

fn describe(body: &MicroBody) -> Value {
    let proofs: Vec<_> = body
        .equivocation_proofs
        .iter()
        .map(|p| {
            let kind = match p {
                EquivocationProof::Fork(_) => "fork",
                EquivocationProof::DoubleProposal(_) => "double proposal",
                EquivocationProof::DoubleVote(_) => "double vote",
            };
            json!({"kind": kind, "bytes": hex::encode(p.serialize_to_vec())})
        })
        .collect();
    let transactions: Vec<_> = body
        .transactions
        .iter()
        .map(|t| {
            json!({"ok": t.succeeded(), "size": t.serialized_size(),
                "hash": t.raw_tx_hash().to_hex()})
        })
        .collect();
    json!({"bytes": hex::encode(body.serialize_to_vec()),
        "root": body.hash::<Blake2sHash>().to_hex(), "proofs": proofs,
        "transactions": transactions})
}
