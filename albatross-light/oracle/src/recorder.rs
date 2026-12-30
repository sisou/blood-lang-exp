//! Gives blocks to upstream's `LightBlockchain` and writes down what it does with them.

use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use nimiq_block::Block;
use nimiq_blockchain_interface::{
    AbstractBlockchain, BlockchainError, BlockchainEvent, Direction, ForkEvent, PushError, PushResult,
};
use nimiq_hash::{Blake2bHash, Blake2sHash};
use nimiq_light_blockchain::LightBlockchain;
use nimiq_primitives::{networks::NetworkId, policy::Policy};
use nimiq_serde::{Deserialize, Serialize};
use parking_lot::RwLock;
use serde_json::{json, Value};
use tokio::sync::broadcast::Receiver;

/// The name of an enum variant, without its fields.
pub fn variant(e: &impl std::fmt::Debug) -> String {
    let s = format!("{e:?}");
    s.split(['(', ' ']).next().unwrap().to_string()
}

pub fn result_name(r: &Result<PushResult, PushError>) -> String {
    match r {
        Ok(r) => format!("{r:?}"),
        Err(PushError::InvalidBlock(e)) => format!("InvalidBlock({})", variant(e)),
        Err(e) => variant(e),
    }
}

pub fn hex_of(b: &Block) -> String {
    hex::encode(b.serialize_to_vec())
}

/// Upstream's light client, with notes on everything it was given and what it did.
pub struct Recorder {
    pub light: Arc<RwLock<LightBlockchain>>,
    genesis: Block,
    network: NetworkId,
    now: u64,
    events: Receiver<BlockchainEvent>,
    forks: Receiver<ForkEvent>,
    steps: Vec<Value>,
    /// Every hash that was ever pushed, for the queries.
    seen: Vec<Blake2bHash>,
}

impl Recorder {
    /// A client that starts from `genesis` and believes that the time is `now`, in milliseconds.
    pub fn new(network: NetworkId, genesis: &Block, now: u64) -> Recorder {
        let light = LightBlockchain::with_genesis(network, genesis.clone());
        light.time.set_offset(now as i64 - clock() as i64);
        Recorder {
            events: light.notifier.subscribe(),
            forks: light.fork_notifier.subscribe(),
            light: Arc::new(RwLock::new(light)),
            genesis: genesis.clone(),
            network,
            now,
            steps: vec![],
            seen: vec![genesis.hash()],
        }
    }

    pub fn head(&self) -> Block {
        self.light.read().head.clone()
    }

    fn events(&mut self) -> Vec<String> {
        let mut out = vec![];
        while let Ok(ForkEvent::Detected(p)) = self.forks.try_recv() {
            out.push(format!(
                "Fork {} {} {} {}",
                p.validator_address().to_hex(),
                p.header1_hash().to_hex(),
                p.header2_hash().to_hex(),
                hex::encode(p.serialize_to_vec()),
            ));
        }
        let list = |v: &[(Blake2bHash, Block)]| {
            v.iter().map(|(h, _)| h.to_hex()).collect::<Vec<_>>().join(",")
        };
        while let Ok(e) = self.events.try_recv() {
            out.push(match e {
                BlockchainEvent::Extended(h) => format!("Extended {}", h.to_hex()),
                BlockchainEvent::HistoryAdopted(h) => format!("HistoryAdopted {}", h.to_hex()),
                BlockchainEvent::Rebranched(a, b) => format!("Rebranched {} {}", list(&a), list(&b)),
                BlockchainEvent::Stored(b) => format!("Stored {}", b.hash().to_hex()),
                BlockchainEvent::Finalized(h) => format!("Finalized {}", h.to_hex()),
                BlockchainEvent::EpochFinalized(h) => format!("EpochFinalized {}", h.to_hex()),
                BlockchainEvent::ProtocolUpgrade(h, v) => {
                    format!("ProtocolUpgrade {} {v}", h.to_hex())
                }
            });
        }
        out
    }

    /// Pushes a block the way a peer would deliver it: encoded, then decoded. The result of a block
    /// that upstream's decoder refuses is "Undecodable", and nothing is pushed.
    fn deliver(
        &mut self,
        op: &str,
        note: &str,
        block: &Block,
        push: impl FnOnce(&RwLock<LightBlockchain>, Block) -> Result<PushResult, PushError>,
    ) -> String {
        let result = match Block::deserialize_from_vec(&block.serialize_to_vec()) {
            Ok(decoded) => {
                self.seen.push(decoded.hash());
                result_name(&push(&self.light, decoded))
            }
            Err(_) => "Undecodable".to_string(),
        };
        let events = self.events();
        let lb = self.light.read();
        let step = json!({"op": op, "note": note, "block": hex_of(block),
            "result": result, "head": lb.head_hash().to_hex(),
            "macro": lb.macro_head_hash().to_hex(), "election": lb.election_head_hash().to_hex(),
            "events": events});
        drop(lb);
        self.steps.push(step);
        result
    }

    pub fn push(&mut self, note: &str, block: &Block) -> String {
        self.deliver("push", note, block, |light, b| {
            LightBlockchain::push(light.upgradable_read(), b)
        })
    }

    pub fn push_macro(&mut self, note: &str, block: &Block) -> String {
        self.deliver("push_macro", note, block, |light, b| {
            LightBlockchain::push_macro(light.upgradable_read(), b)
        })
    }

    pub fn push_pico(&mut self, note: &str, block: &Block) -> String {
        self.deliver("push_pico_election", note, block, |light, b| {
            LightBlockchain::push_pico_election(light.upgradable_read(), b)
        })
    }

    pub fn reset(&mut self) {
        LightBlockchain::reset_blockchain(self.light.upgradable_read());
        let lb = self.light.read();
        self.steps.push(json!({"op": "reset", "head": lb.head_hash().to_hex(),
            "macro": lb.macro_head_hash().to_hex(), "election": lb.election_head_hash().to_hex()}));
    }

    /// Records the answers to the read-only API in the current state.
    pub fn query(&mut self) {
        let lb = self.light.read();
        let hashes = |r: Result<Vec<Block>, BlockchainError>| match r {
            Ok(v) => json!(v.iter().map(|b| b.hash().to_hex()).collect::<Vec<_>>()),
            Err(e) => json!(variant(&e)),
        };
        let mut q = vec![];
        let genesis = Policy::genesis_block_number();
        let head = lb.block_number();

        for n in genesis..=head + 1 {
            let mut at: Vec<_> = lb
                .chain_store
                .get_block_hashes(&n)
                .unwrap_or_default()
                .iter()
                .map(|h| {
                    let i = lb.get_chain_info(h, false).unwrap();
                    json!({"hash": h.to_hex(), "main": i.on_main_chain, "prunable": i.prunable,
                        "successor": i.main_chain_successor.map(|h| h.to_hex())})
                })
                .collect();
            let block = match lb.get_block_at(n, false) {
                Ok(b) => json!(b.hash().to_hex()),
                Err(e) => json!(variant(&e)),
            };
            if !at.is_empty() {
                q.push(json!({"q": "height", "number": n, "block": block, "infos": at.split_off(0)}));
            } else if n % 16 == 0 {
                q.push(json!({"q": "height", "number": n, "block": block, "infos": []}));
            }
        }

        // Starting points: a spread of everything pushed so far, known or not.
        let mut starts: Vec<Blake2bHash> = vec![
            self.genesis.hash(),
            lb.head_hash(),
            lb.macro_head_hash(),
            lb.election_head_hash(),
            Blake2bHash([7; 32]),
        ];
        let stride = (self.seen.len() / 12).max(1);
        starts.extend(self.seen.iter().step_by(stride).cloned());
        for start in &starts {
            q.push(json!({"q": "contains", "hash": start.to_hex(),
                "main": lb.contains(start, false), "any": lb.contains(start, true)}));
            for (name, dir) in [("F", Direction::Forward), ("B", Direction::Backward)] {
                for count in [0u32, 1, 5, 300] {
                    q.push(json!({"q": "blocks", "start": start.to_hex(), "count": count, "dir": name,
                        "res": hashes(lb.get_blocks(start, count, false, dir))}));
                    for elections in [false, true] {
                        q.push(json!({"q": "macros", "start": start.to_hex(), "count": count,
                            "dir": name, "elections": elections,
                            "res": hashes(lb.get_macro_blocks(start, count, false, dir, elections))}));
                    }
                }
            }
        }

        let last_macro = lb.macro_head.block_number();
        for n in [last_macro, last_macro + 1, last_macro + 2, head, head + 1, head + 2] {
            if n <= genesis {
                continue;
            }
            for offset in [0u32, 1, n] {
                let res = match lb.get_proposer_at(n, offset) {
                    Ok(s) => json!([s.number, s.band, s.validator.address.to_hex()]),
                    Err(e) => json!(variant(&e)),
                };
                q.push(json!({"q": "proposer_at", "number": n, "offset": offset, "res": res}));
            }
        }
        for h in [lb.head_hash(), Blake2bHash([7; 32])] {
            let res = match lb.get_proposer_of(&h) {
                Ok(s) => json!([s.number, s.band, s.validator.address.to_hex()]),
                Err(e) => json!(variant(&e)),
            };
            q.push(json!({"q": "proposer_of", "hash": h.to_hex(), "res": res}));
        }
        for epoch in 0..=Policy::epoch_at(head) + 1 {
            let res = match lb.get_validators_for_epoch(epoch) {
                Ok(v) => json!(["set", v.commitment_hash::<Blake2sHash>().to_hex()]),
                Err(e) => json!(variant(&e)),
            };
            let election = lb.chain_store.get_election(epoch).map(|h| h.hash().to_hex());
            q.push(json!({"q": "epoch", "epoch": epoch, "validators": res, "election": election}));
        }
        q.push(json!({"q": "state", "version": lb.current_version(), "number": head,
            "batch": lb.batch_number(), "epoch": lb.epoch_number(),
            "timestamp": lb.timestamp()}));
        drop(lb);
        self.steps.push(json!({"op": "query", "queries": q}));
    }

    /// Everything so far, in the format that `replay/recording.blood` reads.
    pub fn finish(self, name: &str) -> Value {
        let policy = match self.network {
            NetworkId::MainAlbatross => "main",
            NetworkId::TestAlbatross => "test",
            _ => "unit",
        };
        json!({"name": name, "policy": policy, "network": self.network as u8, "now": self.now,
            "genesis": hex_of(&self.genesis), "steps": self.steps})
    }
}

/// The real time, in milliseconds since 1970.
pub fn clock() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64
}
