#!/bin/sh
# Builds the command line program ./qr-scanner and site/scanner.wasm for the web page. Commit the latter after a change.
set -eu
cd "$(dirname "$0")"
blood build -o qr-scanner
blood build qr_scanner.wasm --target wasm32-unknown-unknown --emit cdylib -o site/scanner.wasm
chmod 644 site/scanner.wasm
