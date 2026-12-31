#!/bin/sh
# Rebuilds site/albatross-light.wasm. Run it after changing a .blood file and commit the result.
set -eu
cd "$(dirname "$0")"
blood build albatross_light.web --target wasm32-unknown-unknown --emit cdylib -o site/albatross-light.wasm
chmod 644 site/albatross-light.wasm
