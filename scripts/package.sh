#!/bin/bash
# Packs a built binary for a release: package.sh BINARY VERSION. The archive lands next to it.
# Signs with a Developer ID and notarizes if all five variables below are set. Otherwise the
# archive's name says "unsigned". Setting only some of them is a mistake and stops the release.
set -euo pipefail
binary=$1 version=$2
directory=$(dirname "$binary")
name=wingseat-$version-macos-arm64

secrets=("${CERTIFICATE:-}" "${CERTIFICATE_PASSWORD:-}" "${NOTARY_KEY:-}" "${NOTARY_KEY_ID:-}" "${NOTARY_ISSUER:-}")
present=0
for secret in "${secrets[@]}"; do [ -z "$secret" ] || present=$((present + 1)); done

chmod +x "$binary"
[ "$(lipo -archs "$binary")" = arm64 ]
work=$(mktemp -d)
keychain=$work/signing.keychain-db
trap 'security delete-keychain "$keychain" 2>/dev/null || true; rm -rf "$work"' EXIT

case $present in
0) name=$name-unsigned ;;
5)
  # install.sh asks for the unsigned name, and says that the build is not notarized. Change both.
  # Its own keychain, so the login keychain stays as it is.
  password=$(openssl rand -hex 32)
  base64 -d <<<"$CERTIFICATE" >"$work/certificate.p12"
  base64 -d <<<"$NOTARY_KEY" >"$work/notary.p8"
  security create-keychain -p "$password" "$keychain"
  security unlock-keychain -p "$password" "$keychain"
  security import "$work/certificate.p12" -k "$keychain" -P "$CERTIFICATE_PASSWORD" -T /usr/bin/codesign
  security set-key-partition-list -S apple-tool:,apple: -s -k "$password" "$keychain" >/dev/null
  identity=$(security find-identity -v -p codesigning "$keychain" | awk '/Developer ID Application/ { print $2; exit }')
  [ -n "$identity" ]
  codesign --force --options runtime --timestamp --keychain "$keychain" \
    --sign "$identity" --identifier dev.wingseat.host "$binary"
  codesign --verify --strict "$binary"
  # A bare binary cannot carry its ticket, so macOS looks it up online the first time.
  ditto -c -k "$binary" "$work/notarize.zip"
  xcrun notarytool submit "$work/notarize.zip" --wait --timeout 30m \
    --key "$work/notary.p8" --key-id "$NOTARY_KEY_ID" --issuer "$NOTARY_ISSUER" | tee "$work/notary.txt"
  grep -q "status: Accepted" "$work/notary.txt"
  ;;
*) echo "only $present of the 5 signing secrets are set" >&2; exit 1 ;;
esac

mkdir "$work/$name"
cp "$binary" LICENSE README.md "$work/$name/"
tar -czf "$directory/$name.tar.gz" -C "$work" "$name"
cd "$directory"
shasum -a 256 "$name.tar.gz" >"$name.tar.gz.sha256"
echo "packed $directory/$name.tar.gz"
