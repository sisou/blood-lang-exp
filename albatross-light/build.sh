#!/bin/sh
# Builds the command line program ./albatross-light. A plain `blood build` would name it `cli`, like
# the folder, and fail.
set -eu
cd "$(dirname "$0")"
blood build -o albatross-light
