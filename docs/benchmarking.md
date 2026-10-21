# Benchmarking

Two harnesses run the same four workloads (from `core/tests/roms`), each for
a warm-up and then several runs of `BENCH_FRAMES` frames (the defaults are in
the bench sources), one
`tick_cycles(154 * 456)` call per frame. They report the median and minimum
ms/frame over the runs, the speed as a multiple of real time (59.7275 fps), and
an FNV-1a checksum of the last completed frame.

| name         | ROM                                          | stresses  |
| ------------ | -------------------------------------------- | --------- |
| `dmg-acid2`  | `dmg-acid2.gb`                               | DMG PPU   |
| `cgb-acid2`  | `cgb-acid2.gbc`                              | CGB PPU   |
| `cpu_instrs` | `blargg/cpu_instrs_individual/01-special.gb` | CPU       |
| `dmg_sound`  | `blargg/dmg_sound_singles/01-registers.gb`   | APU       |

The checksum is a determinism guard: it must be identical before and after an
optimisation, and identical between native and wasm. If it changes, behaviour
changed.

## Running

Native (the `bench` profile inherits `release`: fat LTO, one codegen unit):

    cargo bench -p spelpojk-core --bench engine -- [--json] [filter]

Wasm (shipped `wasm-release` profile, opt-level 3, then `wasm-opt --flatten --rereloop -Oz`):

    npm run build:release --workspace spelpojk-wasm
    npm run bench --workspace spelpojk-wasm -- [--json] [--dist debug|release] [--dist-dir <path>] [filter]

`--dist-dir` points at any wasm-bindgen output directory, so an experimental
build can be measured without overwriting `wasm/dist`. Both accept `BENCH_FRAMES`
and `BENCH_JSON=1`. Run on an otherwise idle machine; the min column is the
least noisy figure, the median the most representative.

## Comparing

Save `--json` output before and after a change, then:

    node scripts/bench-compare.mjs before.json after.json

It prints the percentage change in median and min (negative is faster) and
exits non-zero if any checksum differs.

## Profiling

Native: build the bench with line tables, then sample it.

    CARGO_PROFILE_BENCH_DEBUG=1 cargo bench -p spelpojk-core --bench engine --no-run
    samply record target/release/deps/engine-<hash> cpu_instrs
    # or, without samply (macOS):
    target/release/deps/engine-<hash> cpu_instrs & sample $! 8 -file out.txt

Use a filter and a smaller `BENCH_FRAMES` to keep traces short. The binary path
is printed by `--no-run`.

Wasm: let Node write a V8 CPU profile, then open the `.cpuprofile` in Chrome
DevTools (Performance tab, "Load profile") or speedscope.

    node --cpu-prof --cpu-prof-dir=prof wasm/bench/bench.mjs cpu_instrs

The release build strips the name section, so functions show as `wasm-function[N]`.
Profile `--dist debug` (built with `--keep-debug`) to get readable names.
