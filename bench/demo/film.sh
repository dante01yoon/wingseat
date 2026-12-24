#!/bin/bash
# film.sh OUT [TAKE...]: films the demo's takes into OUT, for compose.mjs. All four without names.
# Needs what bench/ios.mjs needs, Screen Recording, Claude Code and ffmpeg.
set -euo pipefail
cd "$(dirname "$0")/../.."
mkdir -p "$1" target/ios
export DEMO_OUT DEMO_TAKES="${*:2}"
DEMO_OUT=$(cd "$1" && pwd)
cargo build --locked
xcrun swiftc -swift-version 5 bench/demo/Cafe.swift -o target/ios/cafe
trap 'rm -f bench/.film.mjs' EXIT
# The simulator, its fingers and its keyboards come from the setup of the test bench.
{ sed '/^\/\/ ---- run them/,$d' bench/ios.mjs; cat bench/demo/takes.mjs; } >bench/.film.mjs
node bench/.film.mjs
