#!/bin/bash
# Prints the version that HEAD should be released as, or nothing if there is nothing to release.
# A version in Cargo.toml without a tag is released as it is: that is how a person picks one.
# Otherwise a change in what the program is built from raises the last number, here in the files.
set -euo pipefail
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml)
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "Cargo.toml has the version '$version', not X.Y.Z" >&2; exit 1; }
tagged() { git rev-parse --quiet --verify "refs/tags/v$1" >/dev/null; }

if tagged "$version"; then
  changed=$(git diff --name-only "v$version" HEAD -- src web ':!web/*.test.js' Cargo.toml Cargo.lock)
  [ -n "$changed" ] || exit 0
  version=${version%.*}.$((${version##*.} + 1))
  ! tagged "$version" || { echo "v$version exists, but Cargo.toml is behind it" >&2; exit 1; }
  VERSION=$version perl -pi -e 's/^version = ".*"$/version = "$ENV{VERSION}"/' Cargo.toml
  VERSION=$version perl -pi -e 's/^version = ".*"$/version = "$ENV{VERSION}"/ if $ours; $ours = /^name = "wingseat"$/' Cargo.lock
fi
echo "$version"
