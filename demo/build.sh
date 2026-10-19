#!/bin/sh
# Build the demo with RGBDS (brew install rgbds) and Python 3.
# Output: roms-local/spelpojk-demo.gbc, which is ignored by git.
set -e
dir=$(cd "$(dirname "$0")" && pwd)
out="$dir/../roms-local/spelpojk-demo.gbc"
mkdir -p "$(dirname "$out")"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
python3 -I "$dir/tools/gen.py" "$tmp"
rgbasm -Wall -I "$tmp" -I "$dir/src" -o "$tmp/main.o" "$dir/src/main.asm"
rgblink -t -n "$tmp/demo.sym" -o "$out" "$tmp/main.o"
rgbfix -v -C -p 0xFF -t SPELPOJKDEMO "$out"
cp "$tmp/demo.sym" "${out%.gbc}.sym"
echo "wrote $out"
