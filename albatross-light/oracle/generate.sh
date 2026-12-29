#!/usr/bin/env bash
# Regenerates ../fixtures by running upstream's own Rust code.
#
#   ./generate.sh                  clones upstream into a temporary directory
#   ./generate.sh path/to/clone    copies an existing clone instead (it is not modified)
#
# The build takes minutes; set CARGO_TARGET_DIR to keep it between runs.
set -euo pipefail

commit=29d28b2690d4b7638166dc2510109e07f60ae481
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

if [ $# -gt 0 ]; then
    git clone --quiet "file://$(cd "$1" && pwd)" "$work/upstream"
else
    git init --quiet "$work/upstream"
    git -C "$work/upstream" fetch --quiet --depth 1 https://github.com/nimiq/core-rs-albatross "$commit"
fi
git -C "$work/upstream" checkout --quiet "$commit"

# The oracle has to be a member of the workspace, to share its lock file and profiles.
cp -r "$here" "$work/upstream/oracle"
sed -i 's/^members = \[/members = [\n  "oracle",/' "$work/upstream/Cargo.toml"

out="$here/../fixtures"
mkdir -p "$out"
cd "$work/upstream"
cargo build --package albatross-light-oracle
bin="${CARGO_TARGET_DIR:-target}/debug/albatross-light-oracle"
"$bin" main "$out" &
"$bin" test "$out" &
"$bin" crypto "$out" &
"$bin" unit "$out" &
for job in $(jobs -p); do wait "$job"; done
