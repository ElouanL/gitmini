#!/bin/sh
# Install the latest gitmini release on macOS:
#
#   curl -fsSL https://raw.githubusercontent.com/ElouanL/gitmini/master/scripts/install.sh | sh
#
# Downloads the app archive for this Mac, checks it against the release SHA256SUMS, and copies gitmini.app to
# /Applications (or ~/Applications when /Applications is not writable). Never uses sudo.
# GITMINI_TAG=v0.3.1 installs a specific release instead of the latest.
set -eu

repo="ElouanL/gitmini"

say() { printf '%s\n' "$*"; }
die() { printf 'gitmini install: %s\n' "$*" >&2; exit 1; }

[ "$(uname -s)" = "Darwin" ] || die "Linux builds are paused for now; this installer supports macOS only (see https://github.com/$repo/releases)."

# A shell running under Rosetta reports x86_64 on Apple Silicon: ask the kernel instead.
arch=$(uname -m)
if [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || echo 0)" = "1" ]; then
  arch=arm64
fi
case "$arch" in
  arm64) asset="gitmini_aarch64.app.tar.gz" ;;
  x86_64) asset="gitmini_x64.app.tar.gz" ;;
  *) die "unsupported architecture: $arch" ;;
esac

if [ -n "${GITMINI_TAG:-}" ]; then
  base="https://github.com/$repo/releases/download/$GITMINI_TAG"
else
  base="https://github.com/$repo/releases/latest/download"
fi

work=$(mktemp -d "${TMPDIR:-/tmp}/gitmini-install.XXXXXX")
trap 'rm -rf "$work"' EXIT INT TERM

say "Downloading $asset..."
curl -fsSL --proto '=https' --tlsv1.2 -o "$work/$asset" "$base/$asset" || die "cannot download $asset"
curl -fsSL --proto '=https' --tlsv1.2 -o "$work/SHA256SUMS" "$base/SHA256SUMS" || die "cannot download SHA256SUMS"

expected=$(awk -v name="$asset" '{ f = $2; sub(/^\*/, "", f); if (f == name) { print $1; exit } }' "$work/SHA256SUMS")
[ -n "$expected" ] || die "$asset is not listed in SHA256SUMS"
actual=$(shasum -a 256 "$work/$asset" | awk '{ print $1 }')
[ "$expected" = "$actual" ] || die "checksum mismatch for $asset (expected $expected, got $actual)"
say "Checksum verified."

mkdir "$work/extract"
tar -xzf "$work/$asset" -C "$work/extract" || die "cannot extract $asset"
[ -d "$work/extract/gitmini.app" ] || die "gitmini.app not found in $asset"

dest="/Applications"
if [ ! -w "$dest" ]; then
  dest="$HOME/Applications"
  mkdir -p "$dest"
fi
# Keep the installed app until the new one is in place.
old="$work/previous.app"
if [ -e "$dest/gitmini.app" ]; then
  mv "$dest/gitmini.app" "$old" || die "cannot replace $dest/gitmini.app"
fi
if ! mv "$work/extract/gitmini.app" "$dest/gitmini.app"; then
  rm -rf "$dest/gitmini.app"
  [ ! -e "$old" ] || mv "$old" "$dest/gitmini.app"
  die "cannot install into $dest"
fi
say "Installed $dest/gitmini.app"

# gitmini drives the git on PATH and needs 2.30 or newer.
if command -v git >/dev/null 2>&1; then
  version=$(git --version 2>/dev/null | awk '{ print $3 }')
  major=${version%%.*}
  rest=${version#*.}
  minor=${rest%%.*}
  case "$major$minor" in
    ''|*[!0-9]*) say "Warning: could not read the git version; gitmini needs git 2.30 or newer." ;;
    *)
      if [ "$major" -lt 2 ] || { [ "$major" -eq 2 ] && [ "$minor" -lt 30 ]; }; then
        say "Warning: git $version is older than 2.30; gitmini needs git 2.30 or newer."
      fi
      ;;
  esac
else
  say "Warning: git was not found in PATH; gitmini needs git 2.30 or newer."
fi
