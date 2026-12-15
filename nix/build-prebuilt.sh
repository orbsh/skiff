#!/usr/bin/env bash
# Build the release binary, publish it to the local box.d mirror beside the CEF distribution
# tarball, and rewrite nix/prebuilt.json with their URLs and flat hashes (the same shape
# Configuration/nixos uses for its prebuilt packages: frozen in the mirror, fetched by FOD).
# Run from anywhere; paths are anchored at the repository root.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

version="$(awk '/^version = / {gsub(/"/, "", $3); print $3; exit}' Cargo.toml)"
dest="${MIRROR_DEST:-$HOME/pub/Assets/nixos}"
base="${MIRROR_BASE:-http://box.d/nixos}"

if [ ! -x target/release/skiffd ]; then
  [ -r "$HOME/.cache/skiff/env" ] && . "$HOME/.cache/skiff/env"
  CARGO_BUILD_BUILD_DIR="$root/target/.build" cargo build -p skiffd --features window --release
fi

cef_root="${CEF_PATH:-$HOME/.local/share/cef}"
cef_tar="$(find "$cef_root" -name 'cef_binary_*_linux64_minimal.tar.bz2' | sort | tail -n 1)"
[ -n "$cef_tar" ] || { echo "no CEF distribution tarball under $cef_root" >&2; exit 1; }

mkdir -p "$dest"
bin_file="$dest/skiffd-$version-x86_64-linux"
cp target/release/skiffd "$bin_file"
cp -n "$cef_tar" "$dest/"
cef_file="$dest/$(basename "$cef_tar")"

bin_hash="$(nix hash file --type sha256 --sri "$bin_file")"
cef_hash="$(nix hash file --type sha256 --sri "$cef_file")"

# Pre-populate the store at the FOD output path (same hash + name), so `nix build` treats the
# fixed-output derivation as already valid and never runs curl inside the sandbox. fetchurl's name
# for the binary is `skiffd`, not the mirror file's basename.
nix store add --mode flat --name skiffd "$bin_file" >/dev/null
nix store add --mode flat "$cef_file" >/dev/null

cat > nix/prebuilt.json <<EOF
{
  "skiffd": {
    "url": "$base/$(basename "$bin_file")",
    "hash": "$bin_hash"
  },
  "cef": {
    "url": "$base/$(basename "$cef_file")",
    "hash": "$cef_hash"
  }
}
EOF
echo "published $bin_file and $cef_file; wrote nix/prebuilt.json"
