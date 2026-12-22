#!/bin/sh
# Release build signed with a stable identity, so macOS keeps permissions granted to this binary
# across rebuilds. Permissions granted to the terminal app you start it from work without this.
set -eu
cd "$(dirname "$0")/.."
cargo build --release
identity=$(security find-identity -v -p codesigning | awk '/Apple Development/ { print $2; exit }')
[ -n "$identity" ] || { echo "no Apple Development identity; left unsigned" >&2; exit 0; }
codesign --force --sign "$identity" --identifier dev.wingseat.host target/release/wingseat
codesign --verify --strict target/release/wingseat
