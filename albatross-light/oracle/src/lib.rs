//! Runs upstream's Rust code and writes down what it does, for the tests of the Blood port.

use std::{fs, io, path::Path};

use serde_json::{json, Value};

pub mod account_chain;
pub mod accounts;
pub mod blocks;
pub mod bodies;
pub mod crypto;
#[cfg(feature = "network")]
pub mod history;
#[cfg(feature = "network")]
pub mod lookups;
#[cfg(feature = "network")]
pub mod messages;
#[cfg(feature = "network")]
pub mod network;
pub mod recorder;
pub mod scenarios;
pub mod transactions;
pub mod trie;
pub mod world;

/// Writes a fixture, with one JSON value per line inside the top-level arrays, so that diffs stay
/// readable.
pub fn write(path: &Path, v: &Value) -> io::Result<()> {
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
    fs::write(path, s)?;
    println!("wrote {}", path.display());
    Ok(())
}
