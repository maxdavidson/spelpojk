#!/bin/sh
# Build the demo with RGBDS (brew install rgbds) and Python 3.
# Output: demo/spelpojk-demo.gbc, which is committed. The symbols for debuggers go
# to roms-local/spelpojk-demo.sym, which is ignored by git.
set -e
dir=$(cd "$(dirname "$0")" && pwd)
out="$dir/spelpojk-demo.gbc"
sym="$dir/../roms-local/spelpojk-demo.sym"
mkdir -p "$(dirname "$sym")"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
python3 -I "$dir/tools/gen.py" "$tmp"
rgbasm -Wall -I "$tmp" -I "$dir/src" -o "$tmp/main.o" "$dir/src/main.asm"
rgblink -t -n "$tmp/demo.sym" -o "$out" "$tmp/main.o"
rgbfix -v -C -p 0xFF -t SPELPOJKDEMO "$out"
cp "$tmp/demo.sym" "$sym"
echo "wrote $out"
