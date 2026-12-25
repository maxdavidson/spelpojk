# spelpojk

A cycle-accurate Game Boy and Game Boy Color emulator in Rust. The core
emulates the machine one M-cycle at a time (one dot at a time inside the
PPU) and is checked against the community's hardware test suites. Three
frontends sit on top of it: a desktop player, a browser player, and an MCP
server that lets an AI agent play and debug games.

## Layout

| Path | What it is |
|---|---|
| [`core/`](core/README.md) | `spelpojk-core`: the emulator. CPU, PPU, APU, timer, serial, DMA, mappers. No platform I/O. |
| [`play/`](play/README.md) | `spelpojk-play`: desktop player (winit, pixels, cpal). |
| [`wasm/`](wasm/README.md) | `spelpojk-wasm`: wasm-bindgen bridge over the core for browsers. Its generated glue is the `spelpojk-wasm` npm package. |
| [`web/`](web/README.md) | Browser player (React, Vite, AudioWorklet), an npm workspace. |
| [`mcp/`](mcp/README.md) | `spelpojk-mcp`: headless MCP server for agents. |
| [`docs/`](docs/) | Architecture, accuracy, and design history. |

## Quick start

The toolchain is pinned in `rust-toolchain.toml`.

```sh
# Play a ROM on the desktop.
cargo run --release -p spelpojk-play -- path/to/game.gb

# Run the browser player (needs wasm-bindgen-cli at the crate's version).
npm install
npm run dev --workspace web

# Run the core's test suite (unit tests and the vendored test ROMs).
cargo test --release -p spelpojk-core
```

The MCP server is registered for Claude Code in `.mcp.json`; see
[`mcp/README.md`](mcp/README.md).

## Accuracy

Measured on the current `main`. The vendored suites run in `cargo test`;
the others are run from a downloaded release or a gitignored local copy, as
described in [`docs/accuracy.md`](docs/accuracy.md).

| Suite | Result |
|---|---|
| Blargg `cpu_instrs`, `instr_timing`, `mem_timing`, `mem_timing2`, `dmg_sound`, `cgb_sound`, `oam_bug`, `halt_bug`, `interrupt_time` | all pass |
| dmg-acid2, cgb-acid2 | pixel-exact |
| Mooneye acceptance (official release, DMG ABC; opt-in, not vendored) | every test for the modelled hardware; the rest are boot tests for dmg0, MGB, SGB and SGB2 |
| Mooneye emulator-only (MBC1, MBC2, MBC5) | all pass |
| Gambatte hwtests (c-sp collection, DMG and CGB runs) | most runs pass; run by hand |
| Mealybug Tearoom, DMG | some pass; run by hand |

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
- [`docs/dwarf-debugging.md`](docs/dwarf-debugging.md): stepping through
  the Rust core in Chrome's debugger via the web player.

## Licence

MIT (see [`LICENSE`](LICENSE)), for the code in this repository. The
vendored test ROMs keep their own terms: the acid2 ROMs are MIT, the
Blargg ROMs state no licence, and the Mooneye suite (GPLv3+) is not
vendored at all — see the READMEs under `core/tests/roms/`.
