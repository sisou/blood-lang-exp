//! Writes the fixtures that `albatross-light` is tested against, by running upstream's own code.
//! Everything is seeded, so two runs produce the same files. See `generate.sh`.

mod blocks;
mod crypto;
mod scenarios;
mod world;

use std::{env, fs, path::Path};

use nimiq_genesis::NetworkInfo;
use nimiq_primitives::{
    networks::NetworkId,
    policy::{Policy, MAINNET_POLICY, TESTNET_POLICY, TEST_POLICY},
};
use nimiq_serde::Serialize;
use serde_json::{json, Value};

/// One JSON value per line inside the top-level arrays, so that diffs stay readable.
pub fn write(dir: &Path, name: &str, v: &Value) {
    let mut s = String::new();
    match v {
        Value::Object(map) => {
            s.push_str("{\n");
            for (i, (k, v)) in map.iter().enumerate() {
                s.push_str(&format!("{}: ", json!(k)));
                match v {
                    Value::Array(items) if !items.is_empty() => {
                        s.push_str("[\n");
                        for (j, item) in items.iter().enumerate() {
                            s.push_str(&item.to_string());
                            s.push_str(if j + 1 < items.len() { ",\n" } else { "\n" });
                        }
                        s.push(']');
                    }
                    v => s.push_str(&v.to_string()),
                }
                s.push_str(if i + 1 < map.len() { ",\n" } else { "\n" });
            }
            s.push_str("}\n");
        }
        v => s = format!("{v}\n"),
    }
    fs::write(dir.join(name), s).unwrap();
    println!("wrote {name}");
}

fn policy_table(name: &str) -> Value {
    let g = Policy::genesis_block_number();
    let (batch, epoch) = (Policy::blocks_per_batch(), Policy::blocks_per_epoch());
    std::panic::set_hook(Box::new(|_| ()));
    let mut numbers = vec![0, 1, batch - 1, epoch - 1, g / 2, g - 1, u32::MAX - 1, u32::MAX];
    for base in [g, g + epoch, g + 2 * epoch, g + 7 * epoch, g + batch, g + 3 * batch] {
        numbers.extend([base - 1, base, base + 1, base + batch - 1, base + batch, base + batch + 1]);
    }
    numbers.sort_unstable();
    numbers.dedup();
    let rows: Vec<_> = numbers
        .iter()
        .map(|&n| {
            // Some of these refuse blocks before genesis by panicking: null stands for that.
            let or_null = |f: fn(u32) -> u32| std::panic::catch_unwind(|| f(n)).ok();
            json!({"n": n,
                "epoch": Policy::epoch_at(n), "epoch_index": Policy::epoch_index_at(n),
                "batch": Policy::batch_at(n), "batch_index": Policy::batch_index_at(n),
                "is_election": Policy::is_election_block_at(n), "is_macro": Policy::is_macro_block_at(n),
                "is_micro": Policy::is_micro_block_at(n),
                "election_after": or_null(Policy::election_block_after),
                "macro_after": or_null(Policy::macro_block_after),
                "election_before": or_null(Policy::election_block_before),
                "macro_before": or_null(Policy::macro_block_before),
                "last_election": or_null(Policy::last_election_block),
                "last_macro": or_null(Policy::last_macro_block)})
        })
        .collect();
    let ofs: Vec<_> = [0u32, 1, 2, 3, 10]
        .iter()
        .map(|&i| json!({"i": i, "first_block_of": Policy::first_block_of(i),
            "first_block_of_batch": Policy::first_block_of_batch(i),
            "election_block_of": Policy::election_block_of(i), "macro_block_of": Policy::macro_block_of(i)}))
        .collect();
    let _ = std::panic::take_hook();
    json!({"policy": name, "genesis": g, "blocks_per_batch": batch,
        "batches_per_epoch": Policy::batches_per_epoch(),
        "max_supported_version": Policy::max_supported_version(), "rows": rows, "of": ofs})
}

fn genesis(dir: &Path, name: &str, id: NetworkId) {
    let info = NetworkInfo::from_network_id(id);
    let block = info.genesis_block();
    fs::write(dir.join(format!("genesis_{name}.dat")), block.serialize_to_vec()).unwrap();
    let mut v = blocks::describe(&block);
    v["network"] = json!(id as u8);
    v["checkpoint"] = info
        .checkpoint()
        .map_or(Value::Null, |c| json!([c.block_number, c.hash.to_hex()]));
    write(dir, &format!("genesis_{name}.json"), &v);
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let dir = Path::new(&args[2]);
    // The policy is global in upstream, so each one needs a process of its own.
    match args[1].as_str() {
        "main" => {
            let _ = Policy::get_or_init(MAINNET_POLICY);
            write(dir, "policy_main.json", &policy_table("main"));
            genesis(dir, "main", NetworkId::MainAlbatross);
        }
        "test" => {
            let _ = Policy::get_or_init(TESTNET_POLICY);
            write(dir, "policy_test.json", &policy_table("test"));
            genesis(dir, "test", NetworkId::TestAlbatross);
        }
        "crypto" => {
            let _ = Policy::get_or_init(TEST_POLICY);
            write(dir, "mnt6.json", &crypto::mnt6());
            write(dir, "bls.json", &crypto::bls());
            write(dir, "ed25519.json", &crypto::ed25519());
            write(dir, "vrf.json", &crypto::vrf());
            write(dir, "hash.json", &crypto::hashes());
        }
        "unit" => {
            let _ = Policy::get_or_init(TEST_POLICY);
            write(dir, "policy_unit.json", &policy_table("unit"));
            genesis(dir, "unit", NetworkId::UnitAlbatross);
            write(dir, "blocks.json", &blocks::fixtures());
            scenarios::all(dir);
        }
        other => panic!("unknown part {other}"),
    }
}
