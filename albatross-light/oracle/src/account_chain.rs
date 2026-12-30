//! A chain whose blocks commit to accounts, and what a node says about some of them after each
//! block.

use nimiq_account::TransactionLog;
use nimiq_block::{Block, MacroHeader, MicroHeader};
use nimiq_keys::Address;
use nimiq_primitives::{coin::Coin, key_nibbles::KeyNibbles, policy::Policy};
use nimiq_serde::Serialize;
use rand::RngExt;
use serde_json::{json, Value};

use crate::{
    accounts::{describe_value, Ledger, DEPOSIT},
    recorder::Recorder,
    transactions::coin,
    trie::{staker_key, text, validator_key},
    world::{Opts, World, NETWORK, NOW},
};

fn nim(value: u64) -> Coin {
    coin(value * Coin::LUNAS_PER_COIN)
}

/// Alice's adventures, and everybody else.
struct Story {
    world: World,
    recorder: Recorder,
    ledger: Ledger,
    alice: Address,
    answers: Vec<Value>,
}

impl Story {
    /// Asks a node whose head is `block` about Alice and the validator that she may stake with.
    fn answer(&mut self, block: &Block) {
        let first = &self.world.keys[0].address;
        let keys = [
            KeyNibbles::from(&self.alice),
            staker_key(&self.alice),
            validator_key(&self.alice),
            validator_key(first),
        ];
        let entries = self.ledger.entries();
        // Neither the network layer nor the node has an error. Then `ResponseTrieProof`.
        let mut response = vec![0, 0];
        response.extend(self.ledger.prove(&keys).serialize_to_vec());
        response.extend(block.hash().serialize_to_vec());
        let values: Vec<_> = keys
            .iter()
            .map(|key| entries.get(key).map(|bytes| describe_value(key, bytes)))
            .collect();
        let answer = json!({"number": block.block_number(), "block": block.hash().to_hex(),
            "state_root": self.ledger.root().to_hex(),
            "keys": keys.iter().map(text).collect::<Vec<_>>(),
            "response": hex::encode(response), "values": values});
        self.answers.push(answer);
    }

    /// The next block, with the accounts as they are now.
    fn next(&mut self, parent: &Block, skip: bool) -> Block {
        let root = self.ledger.root();
        let light = self.recorder.light.read();
        let number = parent.block_number() + 1;
        if Policy::is_macro_block_at(number) {
            let edit = |h: &mut MacroHeader| h.state_root = root.clone();
            let opts = Opts {
                r#macro: Some(&edit),
                ..Default::default()
            };
            return self.world.macro_at(&light, parent, number, opts);
        }
        let edit = |h: &mut MicroHeader| h.state_root = root.clone();
        let opts = Opts {
            micro: Some(&edit),
            ..Default::default()
        };
        if skip {
            self.world.skip(&light, parent, opts)
        } else {
            self.world.micro(&light, parent, opts)
        }
    }

    fn extend(&mut self, note: &str) {
        let head = self.recorder.head();
        let block = self.next(&head, false);
        assert_eq!(self.recorder.push(note, &block), "Extended");
        self.answer(&block);
    }
}

/// The recorded chain, and the answers.
pub fn fixtures() -> (Value, Value) {
    let mut world = World::new(70, 4);
    let alice = Address(world.rng.random());
    let mut ledger = Ledger::empty();
    for _ in 0..20 {
        ledger.put_basic(
            &Address(world.rng.random()),
            world.rng.random_range(1..1_000_000),
        );
    }
    let log = &mut TransactionLog::empty();
    ledger.stake(|contract, store| {
        for keys in &world.keys {
            contract
                .create_validator(
                    store,
                    &keys.address,
                    keys.signing.public,
                    keys.voting.public_key.compress(),
                    keys.address.clone(),
                    None,
                    coin(DEPOSIT),
                    None,
                    None,
                    false,
                    200,
                    log,
                )
                .unwrap();
        }
    });
    let validators = world.set(&[(0, 200), (1, 112), (2, 100), (3, 100)]);
    let mut genesis = world.genesis(validators, 2);
    let Block::Macro(block) = &mut genesis else {
        unreachable!()
    };
    block.header.state_root = ledger.root();
    let recorder = Recorder::new(NETWORK, &genesis, NOW);
    let mut s = Story {
        world,
        recorder,
        ledger,
        alice: alice.clone(),
        answers: vec![],
    };
    let first = s.world.keys[0].address.clone();

    s.answer(&genesis);
    s.extend("201: Alice has no account");
    s.ledger.put_basic(&alice, 5_000_000);
    s.extend("202: she gets 50 NIM");
    s.ledger.put_basic(&alice, 505_000_000);
    s.extend("203: and 5000 more");
    s.ledger.stake(|contract, store| {
        contract
            .create_staker(
                store,
                &alice,
                nim(1000),
                Some(first.clone()),
                Coin::ZERO,
                None,
                log,
            )
            .unwrap();
    });
    s.ledger.put_basic(&alice, 405_000_000);
    s.extend("204: of which she stakes 1000");

    // Two blocks at one height, with different accounts.
    let parent = s.recorder.head();
    s.ledger.put_basic(&alice, 999_999_999);
    let lost = s.next(&parent, false);
    assert_eq!(
        s.recorder
            .push("205: a block that others don't accept", &lost),
        "Extended"
    );
    s.answer(&lost);
    s.ledger.put_basic(&alice, 405_000_000);
    s.ledger.stake(|contract, _| {
        contract
            .punished_slots
            .current_batch_punished_slots
            .insert(first.clone(), [7].into());
    });
    let skip = s.next(&parent, true);
    assert_eq!(
        s.recorder.push("205: a skip block instead", &skip),
        "Rebranched"
    );
    s.answer(&skip);

    s.ledger.stake(|contract, store| {
        contract
            .set_active_stake(store, &alice, nim(400), 206, log)
            .unwrap();
    });
    s.extend("206: she inactivates 600 NIM");
    while s.recorder.head().block_number() < 231 {
        s.ledger.put_basic(
            &Address::burn_address(),
            s.recorder.head().block_number().into(),
        );
        let head = s.recorder.head();
        let block = s.next(&head, false);
        assert_eq!(s.recorder.push("", &block), "Extended");
    }
    let head = s.recorder.head();
    s.answer(&head);
    s.extend("232: a checkpoint block");
    s.ledger.remove(&KeyNibbles::from(&alice));
    s.extend("233: she spends all that isn't staked");
    s.extend("234");

    let answers = json!({"chain": "accounts", "answers": s.answers});
    (s.recorder.finish("accounts"), answers)
}
