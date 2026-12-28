#!/bin/sh
# Rebuilds site/game.wasm. Run it after changing a .blood file and commit the result.
set -eu
cd "$(dirname "$0")"
blood build gray_birds.exports --target wasm32-unknown-unknown --emit cdylib -o site/game.wasm
chmod 644 site/game.wasm
