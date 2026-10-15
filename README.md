# spelpojk

A cycle-accurate Game Boy and Game Boy Color emulator in Rust. The core
emulates the machine one M-cycle at a time (one dot at a time inside the
PPU) and is checked against the community's hardware test suites. Three
frontends sit on top of it: a desktop player, a browser player, and an MCP
server that lets an AI agent play and debug games.

## Layout

| Path | What it is |
|---|---|
| [`core/`](core/README.md) | `spelpojk`: the emulator. CPU, PPU, APU, timer, serial, DMA, mappers. No platform I/O. |
| [`play/`](play/README.md) | `spelpojk-play`: desktop player (winit, pixels, cpal). |
| [`wasm/`](wasm/README.md) | `spelpojk-wasm`: wasm-bindgen bridge over the core for browsers, and its generated glue (`spelpojk-wasm-glue`, an npm package). |
| `src/`, `index.html` (repo root) | Browser player (React, Vite, AudioWorklet), the root npm project. See [`docs/web-player.md`](docs/web-player.md). |
| [`mcp/`](mcp/README.md) | `spelpojk-mcp`: headless MCP server for agents. |
| [`docs/`](docs/) | Architecture, accuracy, and design history. |

## Quick start

The toolchain is pinned in `rust-toolchain.toml`.

```sh
# Play a ROM on the desktop.
cargo run --release -p spelpojk-play -- path/to/game.gb

# Run the browser player (needs wasm-bindgen-cli at the crate's version).
npm install && npm run dev

# Run the core's test suite (unit tests and the vendored test ROMs).
cargo test --release -p spelpojk
```

The MCP server is registered for Claude Code in `.mcp.json`; see
[`mcp/README.md`](mcp/README.md).

## Accuracy

Measured on the current `main`. The vendored suites run in `cargo test`; the
external ones are run from a downloaded release, as described in
[`docs/accuracy.md`](docs/accuracy.md).

| Suite | Result |
|---|---|
| Blargg `cpu_instrs`, `instr_timing`, `mem_timing`, `mem_timing2`, `dmg_sound`, `cgb_sound`, `oam_bug`, `halt_bug`, `interrupt_time` | all pass |
| dmg-acid2, cgb-acid2 | pixel-exact |
| Mooneye acceptance (official release, DMG ABC) | 66/75: every test for the modelled hardware; the 9 others are boot tests for dmg0, MGB, SGB and SGB2 |
| Mooneye emulator-only (MBC1, MBC2, MBC5) | 28/28 |
| Gambatte hwtests (c-sp collection, DMG and CGB runs) | 3689/4891 (75%) |
| Mealybug Tearoom, DMG | 4/24 |

What is not modelled yet, and the timing constants that were fitted to
these suites rather than derived, are listed in
[`docs/accuracy.md`](docs/accuracy.md).

## Documentation

- [`docs/architecture.md`](docs/architecture.md): how the core works: the
  timing model, CPU, PPU, memory and DMA, timer, serial, APU, save states.
- [`docs/accuracy.md`](docs/accuracy.md): test suites, how to run them,
  fitted constants, known gaps.
- [`docs/decisions.md`](docs/decisions.md): design decisions and the
  evidence behind them.
- [`docs/web-player.md`](docs/web-player.md): the browser player: running
  it, controls, pacing and saves.
- [`docs/dwarf-debugging.md`](docs/dwarf-debugging.md): stepping through
  the Rust core in Chrome's debugger via the web player.
- [`docs/history/`](docs/history/): plans and audits from earlier phases,
  kept for reference.

## Licence

MIT, for the code in this repository. The vendored test ROMs keep their own
terms; see the READMEs under `core/tests/roms/`.
