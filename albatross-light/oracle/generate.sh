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
parts=(main test crypto unit accounts transactions messages history)
jobs=()
for part in "${parts[@]}"; do
    oracle run --quiet --features network --bin albatross-light-oracle -- "$part" "$out" &
    jobs+=($!)
done
# All of them are waited for: one that still runs writes files, also after this script has ended.
failed=()
for i in "${!parts[@]}"; do
    wait "${jobs[$i]}" || failed+=("${parts[$i]}")
done
if [ ${#failed[@]} -gt 0 ]; then
    echo "failed, so their files may be old or incomplete: ${failed[*]}" >&2
    exit 1
fi
