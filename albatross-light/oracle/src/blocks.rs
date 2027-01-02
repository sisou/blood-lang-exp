//! Block-level fixtures: encodings, hashes, intrinsic checks and mutated bytes.

use nimiq_block::{Block, MacroBody};
use nimiq_hash::{Blake2sHash, Blake2sHasher, Hash, HashOutput, Hasher};
use nimiq_primitives::policy::Policy;
use nimiq_serde::{Deserialize, Serialize};
use nimiq_transaction::reward::RewardTransaction;
use rand::RngExt;
use serde_json::{json, Value};

use crate::{
    recorder::{hex_of, Recorder},
    world::{Opts, World, NETWORK, NOW},
};

/// The fields a decoder must recover, and every hash derived from them.
pub fn describe(b: &Block) -> Value {
    let mut v = json!({"bytes": hex_of(b), "hash": b.hash().to_hex(), "network": b.network() as u8,
        "version": b.version(), "number": b.block_number(), "timestamp": b.timestamp(),
        "parent": b.parent_hash().to_hex(), "seed": b.seed().to_string(),
        "extra_data": hex::encode(b.extra_data()), "state_root": b.state_root().to_hex(),
        "body_root": b.body_root().to_hex(), "diff_root": b.diff_root().to_hex(),
        "history_root": b.history_root().to_hex(), "skip": b.is_skip()});
    match b {
        Block::Micro(_) => v["type"] = json!("micro"),
        Block::Macro(m) => {
            v["type"] = json!("macro");
            v["round"] = json!(m.header.round);
            v["hash_blake2s"] = json!(m.hash_blake2s().to_hex());
            v["parent_election"] = json!(m.header.parent_election_hash.to_hex());
            v["interlink"] = json!(m
                .header
                .interlink
                .as_ref()
                .map(|l| l.iter().map(|h| h.to_hex()).collect::<Vec<_>>()));
            v["punished"] =
                json!(m.header.next_batch_initial_punished_set.iter().collect::<Vec<_>>());
            if let Some(set) = &m.header.validators {
                v["validators_hash"] = json!(set.hash::<Blake2sHash>().to_hex());
                v["validators_commitment"] = json!(set.commitment_hash::<Blake2sHash>().to_hex());
                v["validators"] = json!(set
                    .iter()
                    .map(|v| json!([v.address.to_hex(), v.voting_key.compressed().to_hex(),
                        v.signing_key.to_hex(), v.slots.start, v.slots.end]))
                    .collect::<Vec<_>>());
            }
            if let Some(body) = &m.body {
                v["body_hash"] = json!(body.hash::<Blake2sHash>().to_hex());
            }
        }
    }
    v
}

fn verify_name(b: &Block, max_timestamp: u64) -> String {
    match b.verify(NETWORK, max_timestamp) {
        Ok(()) => "Ok".into(),
        Err(e) => format!("{e:?}"),
    }
}

pub fn fixtures() -> Value {
    let w = &mut World::new(10, 5);
    let set = w.set(&[(0, 200), (1, 1), (2, 111), (3, 200)]);
    let next_set = w.set(&[(4, 500), (1, 12)]);
    let mut samples = vec![];
    for version in [1u16, 2] {
        let genesis = w.genesis(set.clone(), version);
        let rec = Recorder::new(NETWORK, &genesis, NOW);
        let lb = rec.light.read();
        samples.push(genesis.clone());
        let micro = w.micro(&lb, &genesis, Opts::default());
        samples.push(micro.clone());
        samples.push(w.micro(&lb, &genesis, Opts {
            micro: Some(&|h| h.extra_data.clear()),
            ..Default::default()
        }));
        samples.push(w.skip(&lb, &genesis, Opts::default()));
        let batch = Policy::macro_block_after(genesis.block_number());
        let epoch = Policy::election_block_after(genesis.block_number());
        samples.push(w.macro_at(&lb, &genesis, batch, Opts { round: 300, ..Default::default() }));
        let elect = Some(next_set.clone());
        samples.push(w.macro_at(&lb, &genesis, epoch, Opts { elect, ..Default::default() }));

        // A macro block that still carries its body, once matching the header and once not.
        let body = MacroBody {
            transactions: (0..3u64)
                .map(|i| RewardTransaction {
                    validator_address: w.keys[i as usize].address.clone(),
                    recipient: w.keys[4 - i as usize].address.clone(),
                    value: (i * 1_000_000_007).try_into().unwrap(),
                })
                .collect(),
        };
        let root: Blake2sHash = body.hash();
        for matching in [true, false] {
            let mut b = w.macro_at(&lb, &genesis, batch, Opts {
                r#macro: Some(&|h| {
                    if matching {
                        h.body_root = root.clone();
                    }
                }),
                ..Default::default()
            });
            b.unwrap_macro_ref_mut().body = Some(body.clone());
            samples.push(b);
        }
        // No justification at all.
        let mut b = micro;
        let Block::Micro(m) = &mut b else {
            unreachable!()
        };
        m.justification = None;
        samples.push(b);
    }

    let blocks: Vec<_> = samples.iter().map(describe).collect();
    let mut verify = vec![];
    for (i, b) in samples.iter().enumerate() {
        for max in [NOW, b.timestamp(), b.timestamp() - 1] {
            verify.push(json!({"block": i, "max_timestamp": max, "result": verify_name(b, max)}));
        }
    }

    // Damaged encodings: whatever upstream's decoder accepts, we must read the same way.
    let mut mutated = vec![];
    for (i, b) in samples.iter().enumerate() {
        let good = b.serialize_to_vec();
        let n = if good.len() > 1000 { 25 } else { 60 };
        for k in 0..n {
            let mut bytes = good.clone();
            // Mostly aim at the head and the tail, where the variable-length fields are.
            let at = match k % 4 {
                0 => w.rng.random_range(0..24.min(bytes.len())),
                1 => bytes.len() - 1 - w.rng.random_range(0..60.min(bytes.len())),
                2 => 150 + w.rng.random_range(0..40usize),
                _ => w.rng.random_range(0..bytes.len()),
            };
            match k % 5 {
                0 | 1 => bytes[at] ^= 1 << w.rng.random_range(0..8),
                2 => bytes[at] = w.rng.random(),
                3 if bytes[at] < 0x80 => {
                    // An overlong varint, if this byte ends one.
                    bytes[at] |= 0x80;
                    bytes.insert(at + 1, 0);
                }
                3 => bytes.truncate(at),
                _ => bytes.extend([0, 1, 2]),
            }
            let case = match Block::deserialize_take(&bytes) {
                // `bodies.rs` damages the bodies of micro blocks.
                Ok((Block::Micro(m), _)) if m.body.is_some() => continue,
                Ok((block, rest)) => {
                    let used = bytes.len() - rest.len();
                    let again = block.serialize_to_vec();
                    json!({"bytes": hex::encode(&bytes), "ok": true, "used": used,
                        "hash": block.hash().to_hex(), "verify": verify_name(&block, NOW),
                        "canonical": again == bytes[..used],
                        "again": hex::encode(Blake2sHasher::new().digest(&again).as_bytes())})
                }
                Err(_) => json!({"bytes": hex::encode(&bytes), "ok": false, "of": i}),
            };
            mutated.push(case);
        }
    }
    json!({"blocks": blocks, "verify": verify, "mutated": mutated})
}
