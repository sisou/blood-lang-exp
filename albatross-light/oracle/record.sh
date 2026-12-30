#!/usr/bin/env bash
# Records blocks of Nimiq's test network, and what upstream's light client does with them.
#
#   ./record.sh FILE    all election blocks, the last checkpoint block, and three minutes of new blocks
#
# Options after FILE:
#
#   --seconds N         follow the chain for N seconds instead of 180
#   --elections N       get only the last N election blocks, and trust the first of them
#   --network main      record the main network
#   --seed ADDRESS      connect to this node instead of the usual seed nodes; can be repeated
#
# Ctrl-C ends a recording early and keeps what is there. Afterwards, `albatross-light replay FILE` shows
# whether the Blood program does the same.
#
# The build takes minutes and 5 GB in a temporary folder. Set CARGO_TARGET_DIR to a folder to keep most
# of it between runs. Set UPSTREAM to a clone of core-rs-albatross to copy that instead of downloading.
set -euo pipefail

case ${1:---help} in
    -h | --help)
        sed -n -E '2,/^set/s/^#( |$)//p' "$0"
        exit
        ;;
esac

source "$(dirname "$0")/upstream.sh"
get_upstream
oracle run --features network --bin albatross-light-record -- "$@"
