#!/bin/sh
# Build the flip-frames test ROM with RGBDS (brew install rgbds).
# Output: roms-local/flip-frames.gb, which is ignored by git.
set -e
dir=$(cd "$(dirname "$0")" && pwd)
out="$dir/../../roms-local/flip-frames.gb"
mkdir -p "$(dirname "$out")"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
rgbasm -o "$tmp/flip-frames.o" "$dir/flip-frames.asm"
rgblink -o "$out" "$tmp/flip-frames.o"
rgbfix -v -p 0xFF -t FLIPFRAMES "$out"
echo "wrote $out"
