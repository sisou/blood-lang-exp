//! Whole-chain scenarios. Most mirror a test in upstream's `light-blockchain/tests/push.rs`,
//! with several validators, partial quorums and both header versions.

use std::{ops::Deref, path::Path};

use nimiq_block::{Block, MacroHeader, MicroHeader, MicroJustification};
use nimiq_bls::{CompressedPublicKey, CompressedSignature};
use nimiq_collections::BitSet;
use nimiq_hash::{Blake2bHash, Blake2sHash};
use nimiq_keys::Address;
use nimiq_primitives::{networks::NetworkId, policy::Policy, slots_allocation::Validators};
use nimiq_vrf::VrfSeed;

use crate::{
    recorder::Recorder,
    world::{slot_range, Opts, World, NETWORK, NOW},
    write,
};

const BATCH: u32 = 32;
const EPOCH: u32 = 128;

fn world(seed: u64) -> (World, Validators, Validators) {
    let w = World::new(seed, 7);
    let a = w.set(&[(0, 150), (1, 1), (2, 111), (3, 200), (5, 50)]);
    let b = w.set(&[(1, 100), (2, 30), (4, 250), (6, 132)]);
    (w, a, b)
}

/// Three epochs of every kind of valid block, changing validators and upgrading to version 2.
fn long_chain() -> Recorder {
    let (mut w, a, b) = world(20);
    let mut r = Recorder::new(NETWORK, &w.genesis(a.clone(), 1), NOW);
    r.query();
    for epoch in 0..3 {
        for batch in 0..4 {
            r.extend(&mut w, BATCH - 1, 5);
            let head = r.head();
            let number = head.block_number() + 1;
            let elect = Some(if epoch == 0 { b.clone() } else { a.clone() });
            let upgrade = epoch > 0 && Policy::is_election_block_at(number);
            let block = w.macro_at(r.light.read().deref(), &head, number, Opts {
                round: [0, 1, 2, 9][batch],
                elect,
                r#macro: Some(&|h| {
                    if upgrade {
                        h.version += 1;
                    }
                }),
                ..Default::default()
            });
            assert_eq!(r.push("macro", &block), "Extended");
            if batch % 2 == 1 {
                r.query();
            }
        }
    }
    r.extend(&mut w, 40, 3);
    r.query();
    r
}

type Micro<'a> = &'a dyn Fn(&mut MicroHeader);
type Macro<'a> = &'a dyn Fn(&mut MacroHeader);

/// Every way we could think of to get a block refused, against one state per block type.
fn rejections(version: u16) -> Recorder {
    let (mut w, a, b) = world(30 + version as u64);
    let genesis = w.genesis(a.clone(), version);
    let mut r = Recorder::new(NETWORK, &genesis, NOW);
    r.extend(&mut w, 3, 0);
    let light = r.light.clone();

    let zero_b = || Blake2bHash([0; 32]);
    let micro_edits: Vec<(&str, Micro)> = vec![
        ("network", &|h| h.network = NetworkId::TestAlbatross),
        ("version above the maximum", &|h| h.version = 6),
        ("version zero", &|h| h.version = 0),
        ("version one up", &|h| h.version += 1),
        ("33 bytes of extra data", &|h| h.extra_data = vec![0; 33]),
        ("unknown parent", &|h| h.parent_hash = Blake2bHash([0; 32])),
        ("block number too high", &|h| h.block_number += 1),
        ("block number too low", &|h| h.block_number -= 1),
        ("block number of a macro block", &|h| h.block_number = 232),
        ("timestamp decreases", &|h| h.timestamp -= 60_000),
        ("timestamp too far ahead", &|h| h.timestamp = NOW + 3_600_000),
        ("default seed", &|h| h.seed = VrfSeed::default()),
    ];
    for (note, edit) in &micro_edits {
        let head = r.head();
        let block = w.micro(&light.read(), &head, Opts { micro: Some(edit), ..Default::default() });
        r.push(&format!("micro: {note}"), &block);
        let block = w.skip(&light.read(), &head, Opts { micro: Some(edit), ..Default::default() });
        r.push(&format!("skip: {note}"), &block);
    }
    let head = r.head();
    let block = w.skip(&light.read(), &head, Opts {
        micro: Some(&|h| h.extra_data = vec![1]),
        ..Default::default()
    });
    r.push("skip: any extra data", &block);
    let block = w.skip(&light.read(), &head, Opts {
        micro: Some(&|h| h.timestamp += 1),
        ..Default::default()
    });
    r.push("skip: timestamp off by one", &block);

    let by = w.proposer(&light.read(), &head, head.block_number() + 1);
    let other = (by + 1) % 4;
    let block = w.micro(&light.read(), &head, Opts { sign_as: Some(other), ..Default::default() });
    r.push("micro: signed by someone else", &block);
    let block = w.micro(&light.read(), &head, Opts { vrf_by: Some(other), ..Default::default() });
    r.push("micro: seed by someone else", &block);
    let block = w.micro(&light.read(), &head, Opts {
        vrf_by: Some(other),
        sign_as: Some(other),
        ..Default::default()
    });
    r.push("micro: made by someone else", &block);

    let mut block = w.micro(&light.read(), &head, Opts::default());
    if let Block::Micro(m) = &mut block {
        m.header.state_root = zero_b();
    }
    r.push("micro: header changed after signing", &block);
    if let Block::Micro(m) = &mut block {
        m.justification = None;
    }
    r.push("micro: no justification", &block);

    // Quorums. The justification decides whether a micro block counts as a skip block at all.
    let f2 = Policy::TWO_F_PLUS_ONE as usize;
    let quorums: Vec<(&str, BitSet, Option<BitSet>)> = vec![
        ("exactly 2f+1", slot_range(0..f2), None),
        ("one short of 2f+1", slot_range(0..f2 - 1), None),
        ("nobody", BitSet::new(), None),
        ("everybody", slot_range(0..512), None),
        ("claims one slot too many", slot_range(0..f2 + 1), Some(slot_range(0..f2))),
        ("claims one slot too few", slot_range(0..f2), Some(slot_range(0..f2 + 1))),
        ("slot out of range", (0..f2).chain([512]).collect(), Some(slot_range(0..f2))),
        ("slot far out of range", (0..f2).chain([65536 + 3]).collect(), Some(slot_range(0..f2))),
    ];
    for (note, signers, signed_by) in &quorums {
        let (signers, signed_by) = (Some(signers.clone()), signed_by.clone());
        let block = w.skip(&light.read(), &head, Opts { signers, signed_by, ..Default::default() });
        r.push(&format!("skip: {note}"), &block);
    }
    let mut block = w.skip(&light.read(), &head, Opts::default());
    if let Block::Micro(m) = &mut block {
        m.header.state_root = zero_b();
    }
    r.push("skip: state root changed after signing", &block);
    let mut block = w.skip(&light.read(), &head, Opts::default());
    if let Block::Micro(m) = &mut block {
        let Some(MicroJustification::Skip(p)) = &mut m.justification else { unreachable!() };
        p.sig.signature = CompressedSignature { signature: [0xff; 95] }.into();
    }
    r.push("skip: signature is not a point", &block);
    r.query();

    // Now the same for a checkpoint block...
    let left = genesis.block_number() + BATCH - 1 - r.head().block_number();
    r.extend(&mut w, left, 0);
    macro_rejections(&mut w, &mut r, &quorums, &b, "checkpoint");
    let block = w.next(&light.read(), &r.head(), false);
    r.push("checkpoint: valid", &block);

    // ...and for an election block.
    let left = genesis.block_number() + EPOCH - 1 - r.head().block_number();
    r.extend(&mut w, left, 0);
    macro_rejections(&mut w, &mut r, &quorums[..2], &b, "election");
    election_rejections(&mut w, &mut r, &b);
    r.query();
    r
}

fn macro_rejections(
    w: &mut World,
    r: &mut Recorder,
    quorums: &[(&str, BitSet, Option<BitSet>)],
    elect: &Validators,
    kind: &str,
) {
    let light = r.light.clone();
    let head = r.head();
    let number = head.block_number() + 1;
    let misplaced = |h: &mut MacroHeader| {
        h.validators = match h.validators {
            Some(_) => None,
            None => Some(elect.clone()),
        }
    };
    let edits: Vec<(&str, Macro)> = vec![
        ("network", &|h| h.network = NetworkId::TestAlbatross),
        ("version above the maximum", &|h| h.version = 6),
        ("version zero", &|h| h.version = 0),
        ("version two up", &|h| h.version += 2),
        ("33 bytes of extra data", &|h| h.extra_data = vec![0; 33]),
        ("unknown parent", &|h| h.parent_hash = Blake2bHash([0; 32])),
        ("block number of a micro block", &|h| h.block_number += 1),
        ("block number of the next batch", &|h| h.block_number += BATCH),
        ("block number of an old block", &|h| h.block_number = 200),
        ("timestamp decreases", &|h| h.timestamp -= 600_000),
        ("timestamp too far ahead", &|h| h.timestamp = NOW + 3_600_000),
        ("default seed", &|h| h.seed = VrfSeed::default()),
        ("parent election hash", &|h| h.parent_election_hash = Blake2bHash([0; 32])),
        ("punished slot out of range", &|h| h.next_batch_initial_punished_set.insert(512)),
        ("validators where they don't belong", &misplaced),
    ];
    for (note, edit) in &edits {
        let opts = Opts { r#macro: Some(edit), elect: Some(elect.clone()), ..Default::default() };
        let block = w.macro_at(&light.read(), &head, number, opts);
        r.push(&format!("{kind}: {note}"), &block);
    }
    if kind == "checkpoint" {
        let opts = Opts { r#macro: Some(&|h| h.version += 1), ..Default::default() };
        let block = w.macro_at(&light.read(), &head, number, opts);
        r.push("checkpoint: version one up", &block);
    }
    for (note, signers, signed_by) in quorums {
        let opts = Opts {
            signers: Some(signers.clone()),
            signed_by: signed_by.clone(),
            elect: Some(elect.clone()),
            ..Default::default()
        };
        // Valid ones extend the chain, so only push what fails.
        let block = w.macro_at(&light.read(), &head, number, opts);
        if !["exactly 2f+1", "everybody"].contains(note) {
            r.push(&format!("{kind}: {note}"), &block);
        }
    }
    let opts = Opts { justification_round: Some(3), ..Default::default() };
    let block = w.macro_at(&light.read(), &head, number, opts);
    r.push(&format!("{kind}: justification for another round"), &block);
    let mut block = w.macro_at(&light.read(), &head, number, Opts::default());
    block.unwrap_macro_ref_mut().header.round = 1;
    r.push(&format!("{kind}: proposed in another round"), &block);
    let mut block = w.macro_at(&light.read(), &head, number, Opts::default());
    block.unwrap_macro_ref_mut().header.body_root = Blake2sHash([1; 32]);
    r.push(&format!("{kind}: header changed after signing"), &block);
    block.unwrap_macro_ref_mut().justification = None;
    r.push(&format!("{kind}: no justification"), &block);
}

fn election_rejections(w: &mut World, r: &mut Recorder, elect: &Validators) {
    let light = r.light.clone();
    let head = r.head();
    let number = head.block_number() + 1;
    let gap = {
        let mut s = elect.clone();
        s.validators[1].slots.start += 1;
        s
    };
    let empty = {
        let mut s = w.set(&[(1, 512), (2, 1)]);
        s.validators[1].slots = 512..512;
        s
    };
    let twice = {
        let mut s = elect.clone();
        s.validators[1].address = s.validators[0].address.clone();
        s
    };
    let bad_key = {
        let mut s = elect.clone();
        s.validators[2].voting_key = CompressedPublicKey { public_key: [0xff; 285] }.into();
        s
    };
    let sets: Vec<(&str, Validators)> = vec![
        ("no validators at all", w.set(&[])),
        ("511 slots", w.set(&[(1, 500), (2, 11)])),
        ("513 slots", w.set(&[(1, 500), (2, 13)])),
        ("a gap between bands", gap),
        ("an empty band", empty),
        ("the same address twice", twice),
        ("a voting key that is not a point", bad_key),
    ];
    for (note, set) in sets {
        let block =
            w.macro_at(&light.read(), &head, number, Opts { elect: Some(set), ..Default::default() });
        r.push(&format!("election: {note}"), &block);
    }

    // Swapping what version 1 headers leave out of the hash, and version 2 headers don't.
    let mut block =
        w.macro_at(&light.read(), &head, number, Opts { elect: Some(elect.clone()), ..Default::default() });
    let honest = block.clone();
    let set = block.unwrap_macro_ref_mut().header.validators.as_mut().unwrap();
    set.validators[0].address = Address::from([9u8; 20]);
    block.unwrap_macro_ref_mut().header.cached_hash = None;
    r.push("election: a validator's address swapped after signing", &block);
    r.push("election: the honest block", &honest);
    let number = r.head().block_number();
    if number == honest.block_number() {
        r.push("election: again", &honest);
        let next = w.next(&light.read(), &r.head(), false);
        r.push("micro in the next epoch", &next);
    }
}

/// Forks, rebranches, orphans and known blocks.
fn forks() -> Recorder {
    let (mut w, a, _) = world(40);
    let genesis = w.genesis(a, 1);
    let mut r = Recorder::new(NETWORK, &genesis, NOW);
    let light = r.light.clone();
    r.extend(&mut w, 2, 0);

    // Two micro blocks by the same proposer: a fork, and an equivocation. Then a longer branch.
    let base = r.head();
    let a1 = w.next(&light.read(), &base, false);
    let b1 = w.next(&light.read(), &base, false);
    let b2 = w.next(&light.read(), &b1, false);
    let b3 = w.next(&light.read(), &b2, false);
    r.push("a1", &a1);
    r.push("a1 again", &a1);
    r.push("b2 before its parent", &b2);
    r.push("b1", &b1);
    r.push("b1 again", &b1);
    r.query();
    r.push("b2 makes the other branch longer", &b2);
    r.push("b3", &b3);
    r.query();
    let a2 = w.next(&light.read(), &a1, false);
    let a3 = w.next(&light.read(), &a2, false);
    let a4 = w.next(&light.read(), &a3, false);
    r.push("a2", &a2);
    r.push("a3", &a3);
    r.push("a4 wins the branch back", &a4);
    r.query();

    // More siblings, each reported once.
    let base = r.head();
    for i in 0..4 {
        let s = w.next(&light.read(), &base, false);
        r.push(&format!("sibling {i}"), &s);
    }

    // A skip block beats a micro block at the same height, however long the micro branch is.
    let base = r.head();
    let m1 = w.next(&light.read(), &base, false);
    let m2 = w.next(&light.read(), &m1, false);
    let m3 = w.next(&light.read(), &m2, false);
    let s1 = w.next(&light.read(), &base, true);
    let s1b = w.next(&light.read(), &base, true);
    let s2 = w.next(&light.read(), &s1, false);
    let s2b = w.next(&light.read(), &s1, true);
    for (n, b) in [("m1", &m1), ("m2", &m2), ("s1", &s1), ("m3", &m3), ("s1b", &s1b), ("s2", &s2),
        ("s2b", &s2b), ("s2 again", &s2)]
    {
        r.push(n, b);
    }
    r.query();

    // Blocks of another branch at the same height don't hide an equivocation.
    let base = r.head();
    let p1 = w.next(&light.read(), &base, false);
    let p2 = w.next(&light.read(), &p1, false);
    let p2b = w.next(&light.read(), &p1, false);
    let q1 = w.next(&light.read(), &base, true);
    let q2 = w.next(&light.read(), &q1, false);
    let q2b = w.next(&light.read(), &q1, false);
    for (n, b) in [("q1", &q1), ("q2", &q2), ("p1", &p1), ("p2", &p2), ("p2b", &p2b), ("q2b", &q2b)] {
        r.push(n, b);
    }

    // A skip block deep in the past still wins, until a macro block settles it.
    let base = r.head();
    let mut winner = w.next(&light.read(), &base, true);
    r.extend(&mut w, 5, 0);
    let old_head = r.head();
    r.push("late skip block", &winner);
    for i in 0..3 {
        winner = w.next(&light.read(), &winner, i == 1);
        r.push("on top of it", &winner);
    }
    let late = w.next(&light.read(), &old_head, true);
    r.push("on the losing branch", &late);
    r.query();

    let left = genesis.block_number() + BATCH - 1 - r.head().block_number();
    r.extend(&mut w, left, 4);
    let base = r.head();
    let c1 = w.next(&light.read(), &base, false);
    let c2 = w.next(&light.read(), &base, false);
    r.push("checkpoint", &c1);
    r.push("another checkpoint at the same height", &c2);
    r.push("a block before the checkpoint", &late);
    r.push("the checkpoint again", &c1);
    r.query();

    // Forks right after a macro block.
    let base = r.head();
    let x = w.next(&light.read(), &base, false);
    let y = w.next(&light.read(), &base, true);
    let z = w.next(&light.read(), &base, true);
    r.push("x", &x);
    r.push("y", &y);
    r.push("z", &z);
    r.query();
    r.reset();
    r.query();
    r.extend(&mut w, 2, 0);
    r.query();
    r
}

/// A macro block always wins, even on the branch that was losing.
fn rebranch_to_macro() -> Recorder {
    let (mut w, a, b) = world(50);
    let genesis = w.genesis(a, 1);
    let mut r = Recorder::new(NETWORK, &genesis, NOW);
    let light = r.light.clone();
    for election in [false, true] {
        let number = r.head().block_number() + BATCH;
        let base = r.head();
        let mut inferior = w.next(&light.read(), &base, false);
        let superior = w.next(&light.read(), &base, true);
        r.push("skip block", &superior);
        r.push("losing micro block", &inferior);
        r.extend(&mut w, 4, 0);
        while inferior.block_number() + 1 < number {
            inferior = w.next(&light.read(), &inferior, false);
            r.push("losing branch", &inferior);
        }
        let opts = Opts {
            elect: Some(b.clone()),
            r#macro: Some(&|h| h.version += election as u16),
            ..Default::default()
        };
        let block = w.macro_at(&light.read(), &inferior, number, opts);
        r.push("macro block on the losing branch", &block);
        r.query();
        r.extend(&mut w, 2, 0);
        if !election {
            // On to the last batch of the epoch.
            let left = genesis.block_number() + EPOCH - BATCH - r.head().block_number();
            r.extend(&mut w, left, 7);
        }
    }
    r.query();
    r
}

/// Skipping ahead over macro blocks only, then following micro blocks.
fn macro_sync() -> Recorder {
    let (mut w, a, b) = world(60);
    let genesis = w.genesis(a.clone(), 1);
    let mut r = Recorder::new(NETWORK, &genesis, NOW);
    let light = r.light.clone();
    let at = |n: u32| genesis.block_number() + n;

    let head = r.head();
    let far = w.macro_at(&light.read(), &head, at(EPOCH + BATCH), Opts::default());
    r.push_macro("past the next election block", &far);
    let cp2 = w.macro_at(&light.read(), &head, at(2 * BATCH), Opts::default());
    let cp1 = w.macro_at(&light.read(), &head, at(BATCH), Opts::default());
    r.push("a checkpoint without its parent", &cp2);
    r.push_macro("second checkpoint", &cp2);
    r.push_macro("second checkpoint again", &cp2);
    r.push_macro("first checkpoint, too late", &cp1);
    r.query();

    let head = r.head();
    let number = at(EPOCH);
    let edits: Vec<(&str, Macro)> = vec![
        ("network", &|h| h.network = NetworkId::MainAlbatross),
        ("version two up", &|h| h.version += 2),
        ("version down", &|h| h.version = 0),
        ("timestamp decreases", &|h| h.timestamp -= 60_000),
        ("timestamp too far ahead", &|h| h.timestamp = NOW + 3_600_000),
        ("parent election hash", &|h| h.parent_election_hash = Blake2bHash([0; 32])),
        ("no validators", &|h| h.validators = None),
        // Not checked when macro syncing.
        ("default seed, unknown parent, odd interlink", &|h| {
            h.seed = VrfSeed::default();
            h.interlink = Some(vec![Blake2bHash([3; 32]); 3]);
        }),
    ];
    let (last, edits) = edits.split_last().unwrap();
    for (note, edit) in edits {
        let opts = Opts { r#macro: Some(edit), elect: Some(b.clone()), ..Default::default() };
        let block = w.macro_at(&light.read(), &head, number, opts);
        r.push_macro(note, &block);
    }
    let f2 = Policy::TWO_F_PLUS_ONE as usize;
    let opts = Opts { signers: Some(slot_range(0..f2 - 1)), elect: Some(b.clone()), ..Default::default() };
    let block = w.macro_at(&light.read(), &head, number, opts);
    r.push_macro("one short of 2f+1", &block);
    let opts = Opts { signers: Some(slot_range(100..100 + f2)), elect: Some(b.clone()), ..Default::default() };
    let e1 = w.macro_at(&light.read(), &head, number, opts);
    r.push_macro("exactly 2f+1", &e1);
    r.query();

    // The next epoch is signed by the newly elected validators; upgrade at its end.
    let head = r.head();
    let opts = Opts { r#macro: Some(&|h| h.version += 1), elect: Some(a.clone()), ..Default::default() };
    let e2 = w.macro_at(&light.read(), &head, at(2 * EPOCH), opts);
    r.push_macro("next election, with an upgrade", &e2);
    r.extend(&mut w, BATCH + 3, 4);
    r.query();
    let head = r.head();
    let opts = Opts { r#macro: Some(last.1), elect: Some(a.clone()), ..Default::default() };
    let e3 = w.macro_at(&light.read(), &head, at(3 * EPOCH), opts);
    r.push_macro(last.0, &e3);
    r.query();
    r
}

/// Trust on first use: jump to an election block without checking who signed it.
fn pico_sync() -> Recorder {
    let (mut w, a, b) = world(70);
    let genesis = w.genesis(a.clone(), 1);
    let mut r = Recorder::new(NETWORK, &genesis, NOW);
    let light = r.light.clone();
    let at = |n: u32| genesis.block_number() + n;
    let head = r.head();

    let number = at(5 * EPOCH);
    let edits: Vec<(&str, Macro)> = vec![
        ("network", &|h| h.network = NetworkId::MainAlbatross),
        ("version above the maximum", &|h| h.version = 6),
        ("timestamp too far ahead", &|h| h.timestamp = NOW + 3_600_000),
        ("seed is not a point", &|h| {
            h.seed = nimiq_serde::Deserialize::deserialize_from_vec(&[2u8; 96]).unwrap()
        }),
        ("a voting key is not a point", &|h| {
            h.validators.as_mut().unwrap().validators[0].voting_key =
                CompressedPublicKey { public_key: [0xff; 285] }.into()
        }),
        ("no validators", &|h| h.validators = None),
        ("punished slot out of range", &|h| h.next_batch_initial_punished_set.insert(600)),
    ];
    for (note, edit) in &edits {
        let opts = Opts { r#macro: Some(edit), elect: Some(b.clone()), ..Default::default() };
        let block = w.macro_at(&light.read(), &head, number, opts);
        r.push_pico(note, &block);
    }
    // Nobody signed this one, its version jumps, and it links to nothing we know.
    let opts = Opts {
        r#macro: Some(&|h| {
            h.version = 3;
            h.parent_election_hash = Blake2bHash([5; 32]);
        }),
        signers: Some(BitSet::new()),
        elect: Some(b.clone()),
        ..Default::default()
    };
    let e5 = w.macro_at(&light.read(), &head, number, opts);
    r.push_pico("election block five epochs ahead", &e5);
    r.push_pico("the same again", &e5);
    let older = w.macro_at(&light.read(), &head, at(EPOCH), Opts::default());
    r.push_pico("an older one", &older);
    r.query();

    let checkpoint = w.macro_at(&light.read(), &r.head(), at(5 * EPOCH + BATCH), Opts::default());
    r.push_macro("a checkpoint on top", &checkpoint);
    r.extend(&mut w, BATCH + 5, 6);
    r.query();
    r
}

/// Votes of 64 validators, where the other chains have four or five.
fn many_validators() -> Recorder {
    let mut w = World::new(80, 64);
    let mut spec: Vec<(usize, u16)> = (0..64).map(|i| (i, 8)).collect();
    let all = w.set(&spec);
    let mut r = Recorder::new(NETWORK, &w.genesis(all, 1), NOW);
    let light = r.light.clone();
    let genesis = r.head();
    let at = |n: u32| genesis.block_number() + n;
    r.extend(&mut w, 3, 2);

    // The sum lacks a slot of the last validator.
    let mut most = slot_range(0..512);
    most.remove(511);
    let opts = Opts { signers: Some(slot_range(0..512)), signed_by: Some(most), ..Default::default() };
    let block = w.macro_at(&light.read(), &genesis, at(BATCH), opts);
    r.push_macro("claims one slot too many", &block);
    let opts = Opts { signers: Some(slot_range(0..512)), ..Default::default() };
    let block = w.macro_at(&light.read(), &genesis, at(BATCH), opts);
    r.push_macro("everybody", &block);

    // The next validators are the same ones, but two of them change places.
    spec.swap(0, 63);
    let opts = Opts { elect: Some(w.set(&spec)), ..Default::default() };
    let block = w.macro_at(&light.read(), &r.head(), at(EPOCH), opts);
    r.push_macro("election", &block);
    r.extend(&mut w, 2, 2);
    r.query();
    r
}

pub fn all(dir: &Path) {
    for (name, r) in [
        ("long_chain", long_chain()),
        ("rejections_v1", rejections(1)),
        ("rejections_v2", rejections(2)),
        ("forks", forks()),
        ("rebranch_to_macro", rebranch_to_macro()),
        ("macro_sync", macro_sync()),
        ("pico_sync", pico_sync()),
        ("many_validators", many_validators()),
    ] {
        write(&dir.join(format!("chain_{name}.json")), &r.finish(name)).unwrap();
    }
}
