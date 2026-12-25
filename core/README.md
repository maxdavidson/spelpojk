# spelpojk-core

The emulator itself: SM83 CPU, PPU, APU, timer, serial port, OAM and VRAM
DMA, joypad, and the MBC1, MBC2, MBC3 (with RTC) and MBC5 mappers, for both
DMG and CGB. How it works is in
[`docs/architecture.md`](../docs/architecture.md).

## Portability contract

The crate does no platform I/O: no files, no wall clock, no devices, no
environment. Everything a host owns crosses the boundary as data or as an
injected trait, so the same core runs natively, in wasm, and headless.

| Concern | API |
|---|---|
| Video | `Engine::completed_frame` (BGR555, 160x144), `frames_completed` |
| Audio | `Engine::take_audio` (44.1 kHz stereo `i16`, L,R interleaved), or `audio_buffer` + `consume_audio` for allocation-free reads |
| Input | `Engine::set_button_pressed` |
| Time | `RealTimeClock`, injected with `Engine::set_clock` (the default clock is frozen) |
| Battery saves | `save_battery_bytes` / `load_battery_bytes`, `battery_writes` |
| Save states | `Engine::save_state` / `load_state`, `SaveState::save_into` / `load_from_bytes` |

## Using it

```rust
use spelpojk_core::{Button, Engine};

let rom = std::fs::read("game.gb")?;
// The ROM header picks DMG or CGB; `Engine::new_in_mode` forces one.
let mut emu = Engine::new(rom)?;

loop {
  emu.set_button_pressed(Button::A, true);
  emu.tick_cycles(154 * 456); // one frame of master clocks
  let frame: &[u16] = emu.completed_frame();
  let audio = emu.take_audio();
  // ... present frame, queue audio ...
}
```

`tick_cycles` runs whole instructions, and any VRAM DMA the last one started,
so it can overshoot its budget; it returns the cycles it actually ran.

Debugging hooks: `cpu_regs`, `read` (side-effect free), `write`,
`trace_instructions`, `debug_mapper`, `debug_magic_breakpoints` (counts
`ld b,b`, which Mooneye's tests use to signal the end), and `take_serial`.

## Layout

| Module | Contents |
|---|---|
| `engine.rs`, `engine/` | Public `Engine`, the per-M-cycle scheduler (`tick.rs`), save states (`save.rs`). |
| `cpu.rs`, `cpu/` | Registers and the micro-op executor (`step.rs`), the micro-op tables (`micro.rs`), ALU. `exec.rs`/`flow.rs` are the legacy executor, compiled for tests only as an oracle. |
| `instr.rs` | Opcode decoding (mnemonics, operands). |
| `bus.rs` | CPU-visible address map: device routing and PPU locks. `bus/dma.rs`: the DMA copies and OAM DMA bus conflicts. |
| `memory.rs` | WRAM, VRAM, OAM, HRAM, I/O registers, CGB banking and palettes, the OAM corruption bug. `memory/dma.rs`: DMA state. |
| `ppu.rs`, `ppu/fifo.rs` | Line and mode timing, STAT and interrupts; the per-dot pixel pipeline. |
| `apu.rs`, `apu/` | Registers, frame sequencer, channels, mixer and 44.1 kHz resampler. |
| `timer.rs`, `serial.rs`, `joypad.rs`, `interrupts.rs` | The small devices. |
| `cartridge.rs`, `cartridge/` | Header parsing, mappers, RTC. |
| `time.rs` | Typed cycle units (`MCycles`, `TCycles`, `Speed`). |

## Tests

```sh
cargo test --release -p spelpojk-core
```

- Unit tests live beside the code (`#[cfg(test)]` modules and `src/tests/`).
- `tests/` runs vendored test ROMs: Blargg (`blargg_*.rs`), Mooneye
  (`mooneye.rs`), dmg-acid2 and cgb-acid2, plus behaviour tests for DMA,
  battery saves, save states and system mode.
- ROMs and their provenance and licences are under `tests/roms/`.

Larger suites (Gambatte, Mealybug, the full Mooneye release) are run
outside `cargo test`; see [`docs/accuracy.md`](../docs/accuracy.md).

Save states carry a version (`SAVE_STATE_VERSION` in `engine/save.rs`);
bump it whenever a serialized struct changes, since `postcard` is not
self-describing.
