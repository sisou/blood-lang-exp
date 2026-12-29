//! Primitive-level fixtures: MNT6-753 arithmetic, BLS, Ed25519, the VRF and slot selection.

use ark_ec::{pairing::Pairing, CurveGroup, PrimeGroup};
use ark_ff::{AdditiveGroup, Field, PrimeField, UniformRand, Zero};
use ark_mnt6_753::{Fq, Fq3, Fq6, Fr, G1Projective, G2Affine, G2Projective, MNT6_753};
use ark_serialize::CanonicalSerialize;
use ark_std::rand::{rngs::StdRng as ArkRng, RngCore, SeedableRng};
use nimiq_blockchain_interface::AbstractBlockchain;
use nimiq_bls::{
    AggregatePublicKey, AggregateSignature, CompressedPublicKey, CompressedSignature, KeyPair,
    PublicKey, SecretKey, Signature,
};
use nimiq_collections::BitSet;
use nimiq_hash::{blake2s::Blake2xParameters, Blake2sHash, Blake2sHasher, Hasher};
use nimiq_keys::{Ed25519PublicKey, Ed25519Signature, KeyPair as EdKeyPair, SecureGenerate};
use nimiq_light_blockchain::LightBlockchain;
use nimiq_primitives::policy::Policy;
use nimiq_serde::{Deserialize, Serialize};
use nimiq_vrf::{Rng as _, VrfSeed, VrfUseCase};
use rand::{RngExt, SeedableRng as _};
use serde_json::{json, Value};

fn ser<T: CanonicalSerialize>(x: &T) -> String {
    let mut v = vec![];
    x.serialize_uncompressed(&mut v).unwrap();
    hex::encode(v)
}

fn comp<T: CanonicalSerialize>(x: &T) -> Vec<u8> {
    let mut v = vec![];
    x.serialize_compressed(&mut v).unwrap();
    v
}

/// Affine coordinates as canonical little-endian field elements, without flag bits.
fn g1_xy(p: &G1Projective) -> Value {
    if p.is_zero() {
        return Value::Null;
    }
    let a = p.into_affine();
    json!([ser(&a.x), ser(&a.y)])
}

fn g2_xy(p: &G2Projective) -> Value {
    if p.is_zero() {
        return Value::Null;
    }
    let a = p.into_affine();
    json!([ser(&a.x), ser(&a.y)])
}

fn opt<T: CanonicalSerialize>(x: Option<T>) -> Value {
    x.map_or(Value::Null, |x| json!(ser(&x)))
}

pub fn mnt6() -> Value {
    let rng = &mut ArkRng::seed_from_u64(1);
    let minus_one = -Fq::from(1u64);

    let mut fq = vec![];
    let mut inputs = vec![
        (Fq::zero(), Fq::zero()),
        (Fq::zero(), Fq::from(1u64)),
        (Fq::from(1u64), minus_one),
        (minus_one, minus_one),
        (Fq::from(4u64), Fq::from(2u64)),
    ];
    inputs.extend((0..12).map(|_| (Fq::rand(rng), Fq::rand(rng))));
    for (a, b) in inputs {
        fq.push(json!({"a": ser(&a), "b": ser(&b), "add": ser(&(a + b)), "sub": ser(&(a - b)),
            "mul": ser(&(a * b)), "sqr": ser(&a.square()), "inv": opt(a.inverse()),
            "is_square": a.sqrt().is_some()}));
    }

    let mut fq3 = vec![];
    let mut inputs = vec![
        (Fq3::zero(), Fq3::zero()),
        (Fq3::new(Fq::zero(), Fq::from(1u64), Fq::zero()), Fq3::from(3u64)),
        // Lies in the base field but has no square root there or does: both must work in Fq3.
        (Fq3::from(4u64), Fq3::from(11u64)),
        (-Fq3::from(1u64), Fq3::from(5u64)),
    ];
    inputs.extend((0..10).map(|_| (Fq3::rand(rng), Fq3::rand(rng))));
    for (a, b) in inputs {
        let mut frob = a;
        frob.frobenius_map_in_place(1);
        fq3.push(json!({"a": ser(&a), "b": ser(&b), "mul": ser(&(a * b)), "sqr": ser(&a.square()),
            "inv": opt(a.inverse()), "is_square": a.sqrt().is_some(), "frob1": ser(&frob)}));
    }

    let mut fq6 = vec![];
    for _ in 0..6 {
        let (a, b) = (Fq6::rand(rng), Fq6::rand(rng));
        let frobs: Vec<_> = (1..4).map(|i| ser(&a.frobenius_map(i))).collect();
        fq6.push(json!({"a": ser(&a), "b": ser(&b), "mul": ser(&(a * b)), "sqr": ser(&a.square()),
            "inv": opt(a.inverse()), "frob": frobs}));
    }

    let mut g1 = vec![];
    let mut g2 = vec![];
    for _ in 0..4 {
        let (a, b) = (G1Projective::rand(rng), G1Projective::rand(rng));
        let k = Fr::rand(rng);
        g1.push(json!({"a": g1_xy(&a), "b": g1_xy(&b), "add": g1_xy(&(a + b)),
            "dbl": g1_xy(&a.double()), "k": ser(&k), "mul": g1_xy(&(a * k)),
            "small": 342, "mul_small": g1_xy(&a.mul_bigint([342u64]))}));
        let (a, b) = (G2Projective::rand(rng), G2Projective::rand(rng));
        g2.push(json!({"a": g2_xy(&a), "b": g2_xy(&b), "add": g2_xy(&(a + b)),
            "dbl": g2_xy(&a.double()), "k": ser(&k), "mul": g2_xy(&(a * k)),
            "small": 342, "mul_small": g2_xy(&a.mul_bigint([342u64]))}));
    }

    let mut pairing = vec![];
    for i in 0..4 {
        let (p, q) = if i == 0 {
            (G1Projective::generator(), G2Projective::generator())
        } else {
            (G1Projective::rand(rng), G2Projective::rand(rng))
        };
        let ml = MNT6_753::multi_miller_loop([p], [q]);
        pairing.push(json!({"p": g1_xy(&p), "q": g2_xy(&q),
            "miller_loop": ser(&ml.0),
            "pairing": ser(&MNT6_753::final_exponentiation(ml).unwrap().0)}));
    }

    json!({
        "note": "Field elements are canonical little-endian. Fq3 is c0|c1|c2, Fq6 is c0|c1 over Fq3. Points are [x, y] or null for infinity.",
        "modulus_fq": hex::encode(ark_ff::BigInteger::to_bytes_le(&Fq::MODULUS)),
        "modulus_fr": hex::encode(ark_ff::BigInteger::to_bytes_le(&Fr::MODULUS)),
        "g1_generator": g1_xy(&G1Projective::generator()),
        "g2_generator": g2_xy(&G2Projective::generator()),
        "fq": fq, "fq3": fq3, "fq6": fq6, "g1": g1, "g2": g2, "pairing": pairing,
    })
}

fn sig_case(note: &str, bytes: &[u8]) -> Value {
    let c = CompressedSignature::deserialize_from_vec(bytes).unwrap();
    match c.uncompress() {
        Ok(s) => json!({"note": note, "bytes": hex::encode(bytes), "ok": true,
            "point": g1_xy(&s.signature)}),
        Err(_) => json!({"note": note, "bytes": hex::encode(bytes), "ok": false}),
    }
}

fn pk_case(note: &str, bytes: &[u8]) -> Value {
    let c = CompressedPublicKey { public_key: bytes.try_into().unwrap() };
    match c.uncompress() {
        Ok(s) => json!({"note": note, "bytes": hex::encode(bytes), "ok": true,
            "point": g2_xy(&s.public_key)}),
        Err(_) => json!({"note": note, "bytes": hex::encode(bytes), "ok": false}),
    }
}

/// Encodings around a valid one: flags, ranges and non-points. `coord` is the size of one
/// base field element, of which the last carries the flags.
fn encodings(valid: &[u8], rng: &mut ArkRng) -> Vec<(String, Vec<u8>)> {
    let last = valid.len() - 1;
    let modulus = ark_ff::BigInteger::to_bytes_le(&Fq::MODULUS)[..95].to_vec();
    let mut out: Vec<(String, Vec<u8>)> = vec![("valid".into(), valid.to_vec())];
    for flags in [0x00u8, 0x40, 0x80, 0xc0] {
        let mut b = valid.to_vec();
        b[last] = (b[last] & 0x3f) | flags;
        out.push((format!("x of a point, flag bits {flags:#04x}"), b));
        let mut b = vec![0u8; valid.len()];
        b[last] = flags;
        out.push((format!("x = 0, flag bits {flags:#04x}"), b));
    }
    for bit in 0..6 {
        let mut b = valid.to_vec();
        b[last] |= 1 << bit;
        out.push((format!("bit {bit} of the last byte set"), b));
    }
    for coord in 0..valid.len() / 95 {
        for (name, delta) in [("p - 1", -1i32), ("p", 0), ("p + 1", 1)] {
            let mut b = valid.to_vec();
            let flags = b[last] & 0xc0;
            let dst = &mut b[coord * 95..(coord + 1) * 95];
            dst.copy_from_slice(&modulus);
            dst[0] = (dst[0] as i32 + delta) as u8;
            b[last] |= flags;
            out.push((format!("coordinate {coord} = {name}"), b));
        }
    }
    let mut b = vec![0xffu8; valid.len()];
    out.push(("all 0xff".into(), b.clone()));
    for i in 0..12 {
        rng.fill_bytes(&mut b);
        for coord in 0..valid.len() / 95 {
            b[coord * 95 + 94] = 0;
        }
        b[last] = if i % 2 == 0 { 0x80 } else { 0 };
        out.push(("random x".into(), b.clone()));
    }
    out
}

pub fn bls() -> Value {
    let rng = &mut rand::rngs::StdRng::seed_from_u64(2);
    let ark = &mut ArkRng::seed_from_u64(2);

    let mut keys = vec![];
    for i in 0..5 {
        let kp = match i {
            0 => KeyPair::from(SecretKey { secret_key: Fr::from(1u64) }),
            1 => KeyPair::from(SecretKey { secret_key: -Fr::from(1u64) }),
            _ => KeyPair::generate(rng),
        };
        keys.push(kp);
    }
    let messages: Vec<Blake2sHash> = (0..3).map(|_| Blake2sHash(rng.random())).collect();

    let hash_to_g1: Vec<_> = (0..40)
        .map(|_| {
            let h = Blake2sHash(rng.random());
            let p = Signature::hash_to_g1(h.clone());
            json!({"hash": h.to_hex(), "point": g1_xy(&p)})
        })
        .collect();
    let blake2x: Vec<_> = (0..4usize)
        .map(|i| {
            let input: Vec<u8> = (0..32 * i as u8).collect();
            json!({"offset": i, "input": hex::encode(&input),
                "out": hex::encode(Blake2xParameters::new(i, 0xffff).evaluate(&input))})
        })
        .collect();

    let mut verify = vec![];
    for (i, kp) in keys.iter().enumerate() {
        for (j, m) in messages.iter().enumerate() {
            let sig = kp.sign_hash(m.clone());
            let other = &keys[(i + 1) % keys.len()].public_key;
            let mut case = |note: &str, pk: &PublicKey, m: &Blake2sHash, s: &Signature| {
                verify.push(json!({"note": note, "pk": pk.compress().to_hex(), "hash": m.to_hex(),
                    "sig": s.compress().to_hex(), "ok": pk.verify_hash(m.clone(), s)}));
            };
            case("valid", &kp.public_key, m, &sig);
            if j == 0 {
                case("other key", other, m, &sig);
                case("other message", &kp.public_key, &messages[1], &sig);
                case("negated signature", &kp.public_key, m, &Signature::from(-sig.signature));
                case("infinity signature", &kp.public_key, m, &Signature::from(G1Projective::zero()));
            }
        }
    }
    let zero_pk = PublicKey { public_key: G2Projective::zero() };
    verify.push(json!({"note": "infinity key and signature", "pk": zero_pk.compress().to_hex(),
        "hash": messages[0].to_hex(),
        "sig": Signature::from(G1Projective::zero()).compress().to_hex(),
        "ok": zero_pk.verify_hash(messages[0].clone(), &Signature::from(G1Projective::zero()))}));

    let mut aggregate = vec![];
    for counts in [vec![1u16, 1, 1], vec![100, 200, 42], vec![0, 512, 0, 0], vec![1, 2, 3, 4, 5]] {
        let m = &messages[0];
        let mut pk = AggregatePublicKey::new();
        let mut sigs = vec![];
        let mut parts = vec![];
        for (kp, &n) in keys.iter().zip(&counts) {
            for _ in 0..n {
                pk.aggregate(&kp.public_key);
            }
            if n > 0 {
                sigs.push(kp.sign_hash(m.clone()).multiply(n));
            }
            parts.push(json!([kp.public_key.compress().to_hex(), n]));
        }
        let sig = AggregateSignature::from_signatures(&sigs);
        aggregate.push(json!({"keys": parts, "hash": m.to_hex(),
            "sig": hex::encode(sig.serialize_to_vec()),
            "agg_pk": hex::encode(pk.0.compress().as_ref()),
            "ok": pk.verify_hash(m.clone(), &sig)}));
    }

    let valid = keys[2].sign_hash(messages[0].clone());
    let g1: Vec<_> = encodings(valid.compressed.as_ref(), ark)
        .iter()
        .map(|(n, b)| sig_case(n, b))
        .collect();

    let mut g2: Vec<_> = encodings(keys[2].public_key.compress().as_ref(), ark)
        .iter()
        .map(|(n, b)| pk_case(n, b))
        .collect();
    let mut found = 0;
    while found < 6 {
        let x = Fq3::rand(ark);
        if let Some(p) = G2Affine::get_point_from_x_unchecked(x, found % 2 == 0) {
            let outside = !p.is_in_correct_subgroup_assuming_on_curve();
            assert!(p.is_on_curve() && outside);
            g2.push(pk_case("on the curve, outside the subgroup", &comp(&p)));
            found += 1;
        }
    }

    json!({"blake2x": blake2x, "hash_to_g1": hash_to_g1, "verify": verify, "aggregate": aggregate,
        "decompress_sig": g1, "decompress_pk": g2})
}

/// Canonical and non-canonical encodings of the eight torsion points, plus a few non-points.
fn torsion_encodings() -> Vec<[u8; 32]> {
    let hexes = [
        "0100000000000000000000000000000000000000000000000000000000000000",
        "ecffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
        "0000000000000000000000000000000000000000000000000000000000000080",
        "0000000000000000000000000000000000000000000000000000000000000000",
        "c7176a703d4dd84fba3c0b760d10670f2a2053fa2c39ccc64ec7fd7792ac037a",
        "c7176a703d4dd84fba3c0b760d10670f2a2053fa2c39ccc64ec7fd7792ac03fa",
        "26e8958fc2b227b045c3f489f2ef98f0d5dfac05d3c63339b13802886d53fc05",
        "26e8958fc2b227b045c3f489f2ef98f0d5dfac05d3c63339b13802886d53fc85",
        "0100000000000000000000000000000000000000000000000000000000000080",
        "ecffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
        "eeffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
        "eeffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
        "edffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
        "edffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
    ];
    hexes.iter().map(|h| hex::decode(h).unwrap().try_into().unwrap()).collect()
}

/// The group order of Ed25519, little endian.
const L: [u8; 32] = [
    0xed, 0xd3, 0xf5, 0x5c, 0x1a, 0x63, 0x12, 0x58, 0xd6, 0x9c, 0xf7, 0xa2, 0xde, 0xf9, 0xde, 0x14,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x10,
];

fn add_le(a: &[u8], b: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    let mut carry = 0u16;
    for i in 0..32 {
        let s = a[i] as u16 + b[i] as u16 + carry;
        out[i] = s as u8;
        carry = s >> 8;
    }
    out
}

pub fn ed25519() -> Value {
    let rng = &mut rand::rngs::StdRng::seed_from_u64(3);
    let mut out = vec![];
    let mut case = |note: &str, pk: &[u8], sig: &[u8], msg: &[u8]| {
        let key = Ed25519PublicKey::from_bytes(pk).unwrap();
        let s = Ed25519Signature::from_bytes(sig).unwrap();
        out.push(json!({"note": note, "pk": hex::encode(pk), "sig": hex::encode(sig),
            "msg": hex::encode(msg), "ok": key.verify(&s, msg)}));
    };
    for i in 0..12usize {
        let kp = EdKeyPair::generate(rng);
        let mut msg = vec![0u8; [32, 0, 1, 200][i % 4]];
        msg.iter_mut().for_each(|b| *b = rng.random());
        let pk = kp.public.as_bytes().to_vec();
        let sig = kp.sign(&msg).to_bytes();
        case("valid", &pk, &sig, &msg);
        let mut bad = sig;
        bad[rng.random_range(0..64)] ^= 1 << rng.random_range(0..8);
        case("bit flip in the signature", &pk, &bad, &msg);
        let mut bad = pk.clone();
        bad[rng.random_range(0..32)] ^= 1 << rng.random_range(0..8);
        case("bit flip in the key", &bad, &sig, &msg);
        let mut longer = msg.clone();
        longer.push(0);
        case("other message", &pk, &sig, &longer);
        let mut high_s = sig;
        high_s[32..].copy_from_slice(&add_le(&sig[32..], &L));
        case("s + L", &pk, &high_s, &msg);
    }
    // The ZIP-215 matrix: small-order A and R in every encoding, with s = 0.
    for a in torsion_encodings() {
        for r in torsion_encodings() {
            let mut sig = [0u8; 64];
            sig[..32].copy_from_slice(&r);
            case("small order", &a, &sig, b"Zcash");
        }
    }
    json!({ "cases": out })
}

fn seed_from(bytes: &[u8]) -> VrfSeed {
    VrfSeed::deserialize_from_vec(bytes).unwrap()
}

pub fn vrf() -> Value {
    let rng = &mut rand::rngs::StdRng::seed_from_u64(4);
    let mut verify = vec![];
    let mut case = |note: &str, prev: &VrfSeed, pk: &[u8], nonce: u32, seed: &[u8]| {
        let key = Ed25519PublicKey::from_bytes(pk).unwrap();
        let res = seed_from(seed).verify(prev, &key, nonce);
        verify.push(json!({"note": note, "prev": prev.to_string(), "pk": hex::encode(pk),
            "nonce": nonce, "seed": hex::encode(seed), "ok": res.is_ok()}));
    };
    let mut prev = VrfSeed::default();
    let mut seeds = vec![prev.clone()];
    for i in 0..16u32 {
        let kp = EdKeyPair::generate(rng);
        let pk = kp.public.as_bytes().to_vec();
        let nonce = if i % 5 == 4 { u32::MAX - i } else { i * 1000 };
        let next = prev.sign_next_with_rng(&kp, nonce, rng);
        let bytes = next.serialize_to_vec();
        case("valid", &prev, &pk, nonce, &bytes);
        case("other nonce", &prev, &pk, nonce ^ 1, &bytes);
        for part in 0..3 {
            let mut bad = bytes.clone();
            bad[part * 32 + rng.random_range(0..32)] ^= 1 << rng.random_range(0..8);
            case(["V", "h", "s"][part], &prev, &pk, nonce, &bad);
        }
        for part in 1..3 {
            let mut bad = bytes.clone();
            let shifted = add_le(&bytes[part * 32..(part + 1) * 32], &L);
            bad[part * 32..(part + 1) * 32].copy_from_slice(&shifted);
            case("scalar + L", &prev, &pk, nonce, &bad);
        }
        let mut bad = pk.clone();
        bad[rng.random_range(0..32)] ^= 1 << rng.random_range(0..8);
        case("bit flip in the key", &prev, &bad, nonce, &bytes);
        if i == 3 {
            for t in torsion_encodings() {
                let mut bad = bytes.clone();
                bad[..32].copy_from_slice(&t);
                case("small order V", &prev, &pk, nonce, &bad);
                case("small order key", &prev, &t, nonce, &bytes);
            }
        }
        prev = next;
        seeds.push(prev.clone());
    }

    // Entropy for real seeds, arbitrary bytes and every torsion encoding.
    let mut entropy = vec![];
    let mut candidates: Vec<Vec<u8>> = seeds.iter().map(|s| s.serialize_to_vec()).collect();
    for t in torsion_encodings() {
        candidates.push([&t[..], &[0u8; 64][..]].concat());
    }
    for _ in 0..24 {
        candidates.push((0..96).map(|_| rng.random()).collect());
    }
    for c in &candidates {
        let e = seed_from(c).try_entropy();
        entropy.push(json!({"seed": hex::encode(c),
            "entropy": e.map(|e| hex::encode(e.as_slice()))}));
    }

    let map_to_curve: Vec<_> = (0..40usize)
        .map(|i| {
            let input: Vec<u8> = (0..i * 5).map(|_| rng.random()).collect();
            json!({"input": hex::encode(&input),
                "point": hex::encode(nimiq_vrf::vrf::map_to_curve_compressed(&input))})
        })
        .collect();

    let mut rngs = vec![];
    for seed in &seeds[1..4] {
        for (name, tag) in [
            ("ValidatorSlotSelection", VrfUseCase::ValidatorSlotSelection),
            ("ViewSlotSelection", VrfUseCase::ViewSlotSelection),
            ("RewardDistribution", VrfUseCase::RewardDistribution),
        ] {
            let code = tag as u8;
            let mut r = seed.rng(tag);
            let words: Vec<String> = (0..3).map(|_| r.next_u64().to_string()).collect();
            let below: Vec<_> = [1u64, 2, 3, 512, 511, 1000, u32::MAX as u64]
                .iter()
                .map(|&n| json!([n, r.next_u64_below(n)]))
                .collect();
            rngs.push(json!({"seed": seed.to_string(), "use_case": name, "code": code,
                "words": words, "below": below}));
        }
    }

    // Slot selection with various punished sets.
    let mut slots = vec![];
    let n = Policy::SLOTS as usize;
    let sets: Vec<(&str, BitSet)> = vec![
        ("none", BitSet::new()),
        ("some", (0..n).filter(|i| i % 7 == 3).collect()),
        ("most", (0..n).filter(|i| i % 50 != 1).collect()),
        ("all but one", (0..n).filter(|i| *i != 77).collect()),
        ("all", (0..n).collect()),
    ];
    for (i, seed) in seeds[1..6].iter().enumerate() {
        for (name, set) in &sets {
            for offset in [0u32, 1, 2, 511, 512, 513, 12_345 + i as u32, u32::MAX] {
                let slot = LightBlockchain::compute_slot_number(offset, seed.entropy(), set.clone());
                slots.push(json!({"entropy": hex::encode(seed.entropy().as_slice()),
                    "set": name, "offset": offset, "slot": slot}));
            }
        }
    }
    let sets: Vec<_> = sets
        .iter()
        .map(|(name, s)| json!({"name": name, "slots": s.iter().collect::<Vec<_>>()}))
        .collect();

    json!({"verify": verify, "entropy": entropy, "map_to_curve": map_to_curve, "rng": rngs,
        "slot_sets": sets, "slots": slots})
}

pub fn hashes() -> Value {
    // Leaves of the validator key tree, for the generic merkle construction.
    let rng = &mut rand::rngs::StdRng::seed_from_u64(5);
    let trees: Vec<_> = [1usize, 2, 4, 32]
        .iter()
        .map(|&n| {
            let leaves: Vec<Vec<u8>> = (0..n)
                .map(|_| (0..rng.random_range(0..90)).map(|_| rng.random()).collect())
                .collect();
            let root: Blake2sHash =
                nimiq_primitives::merkle_tree::merkle_tree_construct(leaves.clone());
            json!({"leaves": leaves.iter().map(hex::encode).collect::<Vec<_>>(),
                "root": root.to_hex()})
        })
        .collect();
    json!({"merkle": trees, "blake2s_empty": Blake2sHasher::default().finish().to_hex()})
}
