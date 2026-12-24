#!/bin/sh
# Installs the latest Wingseat release to ~/.local/bin/wingseat, without sudo:
#   curl -fsSL https://raw.githubusercontent.com/dante01yoon/wingseat/main/scripts/install.sh | sh
# If a step fails, everything is as it was before. scripts/install.test.mjs checks that.
set -eu

releases=https://github.com/dante01yoon/wingseat/releases
work='' staged='' made_bin='' made_local=''

fail() {
  echo "wingseat: $1. Nothing was installed or changed." >&2
  exit 1
}

fetch() { curl --proto '=https' -fsSL "$@"; }

clean_up() {
  [ -z "$work" ] || rm -rf "$work"
  [ -z "$staged" ] || rm -f "$staged"
  [ -z "$made_bin" ] || rmdir "$made_bin" 2>/dev/null || true
  [ -z "$made_local" ] || rmdir "$made_local" 2>/dev/null || true
}

# A function, so that a script cut off on its way does nothing.
main() {
  # Not `uname -m`: it says x86_64 in a terminal that runs under Rosetta.
  [ "$(sysctl -n hw.optional.arm64 2>/dev/null)" = 1 ] || fail "this needs a Mac with Apple silicon"
  macos=$(sw_vers -productVersion)
  [ "${macos%%.*}" -ge 14 ] || fail "this needs macOS 14 or later, and this is $macos"

  bin=$HOME/.local/bin
  target=$bin/wingseat
  # Moving a file onto a directory would put it inside.
  [ ! -d "$target" ] || fail "$target is a directory"

  trap clean_up EXIT
  trap 'exit 1' HUP INT TERM
  work=$(mktemp -d) || fail "there is no place for temporary files"

  latest=$(fetch -o /dev/null -w '%{url_effective}' "$releases/latest") || fail "GitHub did not say which release is the latest"
  version=${latest##*/tag/v}
  [ "$version" != "$latest" ] || fail "there is no release yet"
  # shortcut: only the unsigned name, change it and the notice below with the first notarized release.
  name=wingseat-$version-macos-arm64-unsigned

  echo "Wingseat $version is not signed with an Apple Developer ID and not notarized: Apple has not checked it."
  echo "Its checksum shows that the download is complete, not who built it."
  fetch -o "$work/archive" "$releases/download/v$version/$name.tar.gz" || fail "the download failed"
  fetch -o "$work/sha256" "$releases/download/v$version/$name.tar.gz.sha256" || fail "the download of the checksum failed"
  expected=$(cut -d ' ' -f 1 "$work/sha256")
  actual=$(shasum -a 256 "$work/archive" | cut -d ' ' -f 1)
  [ "$actual" = "$expected" ] || fail "the download does not match its checksum"
  tar -xzf "$work/archive" -C "$work" "$name/wingseat" || fail "the archive has no wingseat in it"
  "$work/$name/wingseat" --help >/dev/null || fail "the program does not run on this Mac"

  [ -d "$HOME/.local" ] || made_local=$HOME/.local
  [ -d "$bin" ] || made_bin=$bin
  mkdir -p "$bin" || fail "$bin cannot be made"
  replaced=''
  [ ! -e "$target" ] || replaced=yes
  staged=$bin/.wingseat.$$
  cp "$work/$name/wingseat" "$staged" || fail "$bin cannot be written to"
  mv -f "$staged" "$target" || fail "$target cannot be replaced"
  staged='' made_bin='' made_local=''

  echo
  echo "Installed $target"
  [ -z "$replaced" ] || echo "It replaced the one that was there. Restart a host that is still running."
  echo "To undo: rm $target"
  case ":$PATH:" in
  *":$bin:"*) echo "Next: wingseat doctor" ;;
  *)
    echo "$bin is not in your PATH, and this script does not edit your shell's files."
    echo "Next: $target doctor"
    ;;
  esac
}

main
