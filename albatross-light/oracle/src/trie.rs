//! The trie that accounts are in: its keys, its nodes, and proofs of what it has.

use std::{collections::BTreeMap, slice};

use nimiq_account::StakingContractStore;
use nimiq_hash::{Blake2bHash, Blake2bHasher, Hash, Hasher, SerializeContent};
use nimiq_keys::Address;
use nimiq_primitives::{
    key_nibbles::KeyNibbles,
    policy::Policy,
    trie::{trie_node::TrieNodeChild, trie_proof::TrieProof, trie_proof_node::TrieProofNode},
};
use nimiq_serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::accounts::{Cast, Ledger};

/// The nibbles of a key as text. Upstream's own text for no nibbles isn't empty.
pub fn text(key: &KeyNibbles) -> String {
    if key.is_empty() {
        String::new()
    } else {
        key.to_string()
    }
}

pub fn validator_key(address: &Address) -> KeyNibbles {
    &contract_key() + &StakingContractStore::validator_key(address)
}

pub fn staker_key(address: &Address) -> KeyNibbles {
    &contract_key() + &StakingContractStore::staker_key(address)
}

pub fn tombstone_key(address: &Address) -> KeyNibbles {
    &contract_key() + &StakingContractStore::tombstone_key(address)
}

fn contract_key() -> KeyNibbles {
    KeyNibbles::from(&Policy::STAKING_CONTRACT_ADDRESS)
}

/// Keys as bytes, in requests and proofs.
pub fn keys() -> Vec<Value> {
    let mut good = vec![];
    for text in ["", "0", "f", "00", "a5", "a50", "0123456789abcdef"] {
        let key: KeyNibbles = text.parse().unwrap();
        good.push(json!({"key": text, "bytes": hex::encode(key.serialize_to_vec())}));
    }
    let longest = KeyNibbles::from(&[0xc3; 63][..]);
    good.push(json!({"key": text(&longest), "bytes": hex::encode(longest.serialize_to_vec())}));
    let mut too_long = vec![127, 64];
    too_long.extend([0; 64]);
    let mut more_bytes = vec![126, 64];
    more_bytes.extend([0; 64]);
    let bad = [
        (
            "a nibble that doesn't belong to the key isn't zero",
            vec![3, 2, 0xab, 0xcd],
        ),
        ("fewer bytes than nibbles need", vec![4, 1, 0xab]),
        ("more bytes than nibbles need", vec![2, 2, 0xab, 0xcd]),
        ("127 nibbles", too_long),
        ("64 bytes", more_bytes),
        ("cut off", vec![4, 2, 0xab]),
        (
            "the number of bytes as a varint of two bytes",
            vec![2, 0x81, 0, 0xab],
        ),
    ]
    .map(|(note, bytes)| {
        json!({"note": note, "bytes": hex::encode(&bytes),
            "ok": KeyNibbles::deserialize_all(&bytes).is_ok()})
    });
    good.extend(bad);
    good
}

/// The same as `TrieProof`, whose fields are private.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct RawProof {
    nodes: Vec<RawNode>,
    missing_proven_by: Vec<(KeyNibbles, KeyNibbles)>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct RawNode {
    key: KeyNibbles,
    value: RawValue,
    children: [Option<TrieNodeChild>; 16],
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
enum RawValue {
    None,
    Leaf(Vec<u8>),
    HybridHash(Blake2bHash),
    Hybrid(Vec<u8>),
}

impl RawProof {
    fn node(&mut self, key: &KeyNibbles) -> &mut RawNode {
        self.nodes.iter_mut().find(|n| n.key == *key).unwrap()
    }
}

impl RawNode {
    fn upstream(&self) -> TrieProofNode {
        TrieProofNode::deserialize_all(&self.serialize_to_vec()).unwrap()
    }
}

/// Nodes of a trie, what is hashed of them, and their hashes.
pub fn nodes(ledger: &Ledger, c: &Cast) -> Vec<Value> {
    let keys = [
        KeyNibbles::from(&c.alice),
        contract_key(),
        staker_key(&c.nobody),
        KeyNibbles::from(&c.nobody),
    ];
    let mut nodes = raw(&ledger.prove(&keys)).nodes;
    // The contract without its value.
    nodes.extend(
        raw(&ledger.prove(&keys[2..3]))
            .nodes
            .into_iter()
            .filter(|n| n.key == contract_key()),
    );
    let empty = Ledger::empty();
    nodes.extend(raw(&empty.prove(&keys[..1])).nodes);
    nodes
        .iter()
        .map(|node| {
            let upstream = node.upstream();
            let mut content = vec![];
            SerializeContent::serialize_content::<_, Blake2bHash>(&upstream, &mut content).unwrap();
            assert_eq!(
                Blake2bHasher::default().digest(&content),
                upstream.hash::<Blake2bHash>()
            );
            let value = match node.value {
                RawValue::None => "none",
                RawValue::Leaf(_) => "leaf",
                RawValue::HybridHash(_) => "hash",
                RawValue::Hybrid(_) => "hybrid",
            };
            let children: Vec<_> = node
                .children
                .iter()
                .enumerate()
                .filter_map(|(i, child)| {
                    child
                        .as_ref()
                        .map(|child| json!([i, text(&child.suffix), child.hash.to_hex()]))
                })
                .collect();
            json!({"key": text(&node.key), "value": value, "children": children,
                "bytes": hex::encode(node.serialize_to_vec()), "hashed": hex::encode(&content),
                "hash": upstream.hash::<Blake2bHash>().to_hex()})
        })
        .collect()
}

fn raw(proof: &TrieProof) -> RawProof {
    RawProof::deserialize_all(&proof.serialize_to_vec()).unwrap()
}

type Values = Vec<Option<Vec<u8>>>;

/// What upstream makes of a proof: the values in the order of `keys`, or why it refuses it.
fn upstream(root: &Blake2bHash, keys: &[KeyNibbles], bytes: &[u8]) -> Result<Values, &'static str> {
    let proof = TrieProof::deserialize_all(bytes).map_err(|_| "undecodable")?;
    let values = proof.verify_values(root, &keys.iter().collect::<Vec<_>>());
    let mut values = values.map_err(|e| e.0)?;
    Ok(keys.iter().map(|key| values.remove(key).unwrap()).collect())
}

/// The same question, answered by going down from the root to each key, as the port does it. The
/// order of the nodes and what the proof says about missing keys don't matter for this.
fn walk(root: &Blake2bHash, keys: &[KeyNibbles], bytes: &[u8]) -> Result<Values, &'static str> {
    let proof = RawProof::deserialize_all(bytes).map_err(|_| "undecodable")?;
    let find = |wanted: &KeyNibbles| -> Result<Option<Vec<u8>>, &'static str> {
        let mut at = KeyNibbles::ROOT;
        let mut hash = root.clone();
        loop {
            let node = proof
                .nodes
                .iter()
                .find(|node| node.key == at)
                .ok_or("a node is missing")?;
            if node.upstream().hash::<Blake2bHash>() != hash {
                return Err("wrong hash");
            }
            if at == *wanted {
                return match &node.value {
                    RawValue::None => Ok(None),
                    RawValue::Leaf(value) | RawValue::Hybrid(value) => Ok(Some(value.clone())),
                    RawValue::HybridHash(_) => Err("the value is missing"),
                };
            }
            let Some(child) = &node.children[wanted.get(at.len()).unwrap()] else {
                return Ok(None);
            };
            let next = at.checked_add(&child.suffix).ok_or("malformed")?;
            if next.len() == at.len() {
                return Err("malformed");
            }
            if !next.is_prefix_of(wanted) {
                return Ok(None);
            }
            at = next;
            hash = child.hash.clone();
        }
    };
    keys.iter().map(find).collect()
}

/// A trie, and the proofs that are made of it.
struct Proofs<'a> {
    trie: &'a str,
    ledger: &'a Ledger,
    root: Blake2bHash,
    entries: BTreeMap<KeyNibbles, Vec<u8>>,
    cases: Vec<Value>,
}

impl Proofs<'_> {
    fn new<'a>(trie: &'a str, ledger: &'a Ledger) -> Proofs<'a> {
        Proofs {
            trie,
            ledger,
            root: ledger.root(),
            entries: ledger.entries(),
            cases: vec![],
        }
    }

    fn truth(&self, keys: &[KeyNibbles]) -> Values {
        keys.iter()
            .map(|key| self.entries.get(key).cloned())
            .collect()
    }

    /// Writes down what comes of a proof. Whoever accepts one has to find what is in the trie.
    fn check(&mut self, note: &str, root: &Blake2bHash, keys: &[KeyNibbles], bytes: &[u8]) {
        let result = upstream(root, keys, bytes);
        let walked = walk(root, keys, bytes);
        if let Ok(values) = &result {
            assert_eq!(walked.as_ref(), Ok(values), "{note}");
        }
        if let Ok(values) = &walked {
            assert_eq!(*values, self.truth(keys), "{note}");
        }
        let values = walked.as_ref().ok().map(|values| {
            values
                .iter()
                .map(|value| value.as_ref().map(hex::encode))
                .collect::<Vec<_>>()
        });
        let case = json!({"trie": self.trie, "note": note, "root": root.to_hex(),
            "keys": keys.iter().map(text).collect::<Vec<_>>(),
            "proof": hex::encode(bytes), "upstream": result.err().unwrap_or("Ok"),
            "walk": walked.err().unwrap_or("Ok"), "values": values});
        self.cases.push(case);
    }

    /// A proof as a node makes it.
    fn honest(&mut self, note: &str, keys: &[KeyNibbles]) -> RawProof {
        let proof = self.ledger.prove(keys);
        let root = self.root.clone();
        self.check(note, &root, keys, &proof.serialize_to_vec());
        assert_eq!(self.cases.last().unwrap()["upstream"], "Ok", "{note}");
        raw(&proof)
    }

    fn changed(
        &mut self,
        note: &str,
        keys: &[KeyNibbles],
        proof: &RawProof,
        edit: impl FnOnce(&mut RawProof),
    ) {
        let mut proof = proof.clone();
        edit(&mut proof);
        let root = self.root.clone();
        self.check(note, &root, keys, &proof.serialize_to_vec());
    }
}

/// Proofs from the trie with accounts, and damaged ones.
pub fn account_proofs(ledger: &Ledger, c: &Cast) -> Vec<Value> {
    let p = &mut Proofs::new("accounts", ledger);
    let account = |address: &Address| KeyNibbles::from(address);
    let (alice, bob) = (account(&c.alice), account(&c.bob));
    let nobody = account(&c.nobody);

    let some = slice::from_ref(&alice);
    let one = p.honest("an account", some);
    p.honest("two accounts", &[bob.clone(), alice.clone()]);
    p.honest("no account", slice::from_ref(&nobody));
    let two = &[alice.clone(), nobody.clone()];
    let both = p.honest("an account and none", two);
    let twins = p.honest(
        "two accounts whose addresses only differ in the last nibble",
        &c.twins.each_ref().map(account),
    );
    let mut triplet = c.twins[0].clone();
    triplet.0[19] ^= 2;
    p.honest(
        "no account, but two with addresses that only differ in the last nibble",
        &[account(&triplet)],
    );
    p.honest("a vesting contract", &[account(&c.vesting[0])]);
    p.honest("a hashed timelocked contract", &[account(&c.htlcs[2])]);
    p.honest(
        "an account, its stake, and that it is no validator",
        &[alice.clone(), staker_key(&c.alice), validator_key(&c.alice)],
    );
    p.honest(
        "neither account, nor stake, nor validator",
        &[
            nobody.clone(),
            staker_key(&c.nobody),
            validator_key(&c.nobody),
        ],
    );
    p.honest(
        "a stake and its validator",
        &[staker_key(&c.bob), validator_key(&c.validators[0])],
    );
    p.honest(
        "a stake with a validator that is gone",
        &[
            staker_key(&c.dave),
            validator_key(&c.validators[5]),
            tombstone_key(&c.validators[5]),
        ],
    );
    let contract = p.honest("the staking contract", &[contract_key()]);
    let with_contract = p.honest(
        "the staking contract and a stake",
        &[contract_key(), staker_key(&c.alice)],
    );
    p.honest(
        "the root, which never has a value",
        &[KeyNibbles::ROOT, alice.clone()],
    );
    p.honest("a node without a value", &[alice.slice(0, 1)]);

    // Proofs that don't belong to the question or the block, or are damaged.
    p.check(
        "for another block",
        &Blake2bHash([1; 32]),
        some,
        &one.serialize_to_vec(),
    );
    p.changed("a higher balance", some, &one, |p| {
        let RawValue::Leaf(value) = &mut p.nodes[0].value else {
            panic!()
        };
        value[1] ^= 1;
    });
    p.changed("a wrong hash in the root", some, &one, |p| {
        let child = p
            .nodes
            .last_mut()
            .unwrap()
            .children
            .iter_mut()
            .flatten()
            .next_back()
            .unwrap();
        child.hash.0[0] ^= 1;
    });
    p.changed("another key for a leaf", some, &one, |p| {
        p.nodes[0].key = nobody.clone()
    });
    p.changed("no nodes", some, &one, |p| p.nodes.clear());
    p.changed("without the root", some, &one, |p| drop(p.nodes.pop()));
    p.changed("without the leaf", some, &one, |p| drop(p.nodes.remove(0)));
    p.changed("without a node on the way", some, &one, |p| {
        drop(p.nodes.remove(1))
    });
    p.changed("only the root", some, &one, |p| {
        drop(p.nodes.drain(..p.nodes.len() - 1))
    });
    p.changed("the leaf twice", some, &one, |p| {
        p.nodes.insert(0, p.nodes[0].clone())
    });
    p.changed("the root first", some, &one, |p| p.nodes.reverse());
    p.changed("an account that nobody asked for", some, &both, |_| {});
    p.changed(
        "two accounts, but only one was asked for",
        &[account(&c.twins[1])],
        &twins,
        |_| {},
    );
    p.changed(
        "an answer to another question",
        slice::from_ref(&bob),
        &one,
        |_| {},
    );
    p.changed("a part of the answer", two, &one, |_| {});

    // What proves that a key is missing.
    let parent = both.missing_proven_by[0].1.clone();
    let above = one.nodes[1].key.clone();
    p.changed(
        "doesn't say what proves that a key is missing",
        two,
        &both,
        |p| p.missing_proven_by.clear(),
    );
    p.changed(
        "a node that is too high proves that a key is missing",
        two,
        &both,
        |p| p.missing_proven_by[0].1 = KeyNibbles::ROOT,
    );
    p.changed("a leaf proves that a key is missing", two, &both, |p| {
        p.missing_proven_by[0].1 = alice.clone();
    });
    p.changed(
        "a node that isn't there proves that a key is missing",
        two,
        &both,
        |p| p.missing_proven_by[0].1 = "0123".parse().unwrap(),
    );
    p.changed("claims that an account is missing", some, &one, |p| {
        p.nodes.remove(0);
        p.missing_proven_by.push((alice.clone(), above.clone()));
    });
    p.changed(
        "claims that an account is missing, but has it",
        some,
        &one,
        |p| p.missing_proven_by.push((alice.clone(), above.clone())),
    );
    p.changed("explains a key that nobody asked for", two, &both, |p| {
        p.missing_proven_by.push((bob.clone(), parent.clone()));
        p.missing_proven_by.reverse();
    });
    p.changed(
        "explains a key twice, the last time right",
        two,
        &both,
        |p| {
            p.missing_proven_by
                .insert(0, (nobody.clone(), KeyNibbles::ROOT))
        },
    );

    // Nodes with both a value and children.
    p.changed(
        "only the hash of a value that was asked for",
        &[contract_key()],
        &contract,
        |p| {
            let node = p.node(&contract_key());
            let RawValue::Hybrid(value) = &node.value else {
                panic!()
            };
            node.value = RawValue::HybridHash(value.hash());
        },
    );
    p.changed(
        "a value with children that nobody asked for",
        &[staker_key(&c.alice)],
        &with_contract,
        |_| {},
    );
    p.changed("a leaf as if it had children", some, &one, |p| {
        let RawValue::Leaf(value) = p.nodes[0].value.clone() else {
            panic!()
        };
        p.nodes[0].value = RawValue::Hybrid(value);
    });
    p.changed(
        "a value with children as if it were a leaf",
        &[contract_key()],
        &contract,
        |p| {
            let node = p.node(&contract_key());
            let RawValue::Hybrid(value) = node.value.clone() else {
                panic!()
            };
            node.value = RawValue::Leaf(value);
        },
    );

    // Bytes.
    let bytes = one.serialize_to_vec();
    let root = p.root.clone();
    p.check("cut off", &root, some, &bytes[..bytes.len() - 1]);
    let mut count = vec![bytes[0] | 0x80, 0];
    count.extend(&bytes[1..]);
    p.check(
        "the number of nodes as a varint of two bytes",
        &root,
        some,
        &count,
    );
    let mut unknown = bytes.clone();
    unknown[1 + 2 + 20] = 4;
    p.check("an unknown kind of value", &root, some, &unknown);
    std::mem::take(&mut p.cases)
}

/// The entries of a trie with short keys, and proofs for places that the trie with accounts doesn't
/// have.
pub fn small_proofs() -> (Vec<Value>, Vec<Value>) {
    let ledger = Ledger::empty();
    let key = |text: &str| -> KeyNibbles { text.parse().unwrap() };
    for (i, text) in [
        "1", "1234", "12345678", "1235", "2", "9abc", "9abcd0", "9abcd1",
    ]
    .iter()
    .enumerate()
    {
        ledger.put(&key(text), i as u8);
    }
    let p = &mut Proofs::new("small", &ledger);
    p.honest("a value with children", &[key("1")]);
    p.honest("a value with a child", &[key("1234")]);
    p.honest(
        "all values",
        &ledger.entries().into_keys().collect::<Vec<_>>(),
    );
    p.honest("a key where a branch is", &[key("123")]);
    p.honest("a key in the middle of the way to a child", &[key("12")]);
    p.honest("a key that leaves the way to a child", &[key("1299")]);
    p.honest("a key without a first nibble in the trie", &[key("f000")]);
    p.honest("a key below a branch", &[key("9abcdf")]);
    p.honest("two missing keys at the same node", &[key("12"), key("13")]);
    p.honest(
        "all kinds at once",
        &["13", "1234", "f", "9abcd", "123", "12345678"].map(key),
    );

    let below = &[key("21")][..];
    let proof = p.ledger.prove(below).serialize_to_vec();
    let root = p.root.clone();
    p.check("a key below a leaf", &root, below, &proof);
    let entries = p
        .entries
        .iter()
        .map(|(key, value)| json!({"key": text(key), "bytes": hex::encode(value)}))
        .collect();
    (entries, std::mem::take(&mut p.cases))
}
