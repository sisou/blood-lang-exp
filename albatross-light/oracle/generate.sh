#!/usr/bin/env bash
# Regenerates ../fixtures by running upstream's own Rust code, all but the recordings of real connections:
# chain_testnet.json, checkpoint.json, gossipsub.json, noise.json, payments.json, sending.json and yamux.json.
#
#   ./generate.sh                           downloads upstream into a temporary folder
#   UPSTREAM=path/to/clone ./generate.sh    copies an existing clone instead (it is not modified)
#
# The build takes minutes. Set CARGO_TARGET_DIR to a folder to keep most of it between runs.
set -euo pipefail

source "$(dirname "$0")/upstream.sh"
get_upstream
oracle build --features network --bin albatross-light-oracle

out="$here/../fixtures"
mkdir -p "$out"
for part in main test crypto unit accounts transactions messages history; do
    oracle run --quiet --features network --bin albatross-light-oracle -- "$part" "$out" &
done
for job in $(jobs -p); do wait "$job"; done
