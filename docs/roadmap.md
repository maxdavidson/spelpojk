# Game Boy Engine Roadmap

## Overview
Engine core complete: all 12 Blargg dmg_sound tests pass, 11/11 cpu_instrs, opcode_reference, test_rom_read. Flat Bus architecture wired.

## Milestones

### Stage 1: Sprites ✅
- OAM scan (10/line, OAM order), 8×8/8×16 with pairing
- X/Y flip, OBP0/1, transparent-0, behind-BG flag
- Per-line BG-ID buffer for sprite priority mixing
- 5 new unit tests (all passing)

### Stage 2: PPU correctness 🟡
- Background + window + framebuffer (BGR555)
- DMG 144 lines verified
- STAT modes, VRAM/OAM blocking — in progress
- OAM DMA ($FF46) ✅ (instant model, bus-readable sources; 4 tests)

### Stage 3: Cartridge breadth 🟡
- MBC3 RTC wall-clock — not started
- MBC5 battery/rumble — not started

### Stage 4: Audio synthesis + frontend ✅
- DMG APU register/timing model (complete, Blargg 12/12 pass)
- Synthesis: square duty oscillators, wave-RAM playback, noise LFSR,
  NR50/NR51 mixing, 44.1 kHz mono drain (`Engine::take_audio`)
- Structural tests: 440 Hz zero-crossing, envelope slope, LFSR
  determinism, wave ramp swing, silence gating
- Playable minifb frontend (4x window, keyboard map, 60fps pacing,
  cpal audio with silent fallback, battery autosave)

### Stage 5: Accuracy backlog ⬜
- Timer micro-edges — not started
- HALT micro-edge — not started
- LCD-disable — not started

### Stage 6: CGB 🟡
- In progress via `docs/cgb-plan.md`: phases 0-5 done (mode plumbing,
  WRAM/VRAM banking, palette RAM + color render, double speed, HDMA, small
  regs IR/PCM/palettes).
- Remaining: phase 6 acceptance (`cgb-acid2` is now an automated pixel
  gate, `tests/cgb_acid2.rs`; it fails in two rectangular bands, see the
  test. Blargg `cgb_sound` is 12/12). `dmg-acid2` is gated the same way
  (`tests/dmg_acid2.rs`, 3.5% of pixels off, all in one band).

## Work State

### Completed
- CPU decode + execute (incl. Undefined opcode, round-trip encoding test)
- Timer (DIV/TIMA/TMA/TAC with correct intervals; timer interrupt)
- Serial (SB/SC; SB write; SC capture + bit 7 clear)
- APU (read-back masks, ARPU, flags; 12/12 dmg_sound)
- Interrupt dispatch (vectors/priority/HALT bug/EI timing +20 T service)
- Joypad ($FF00 matrix; select/status matrix; falling-edge interrupt)
- PPU (background + window + framebuffer; DMG 144 lines)
- Flat Bus (Bus<'a> mediates all subsystems)
- Clippy: Bucket A fixes; Zero new warnings beyond pre-existing
- Copyright cleanup: commercial ROMs out; synthetic header tests; logo enforcement dropped; attribution file
- Round-trip test: encode(decode(op)) reproduces bytes for all 501 opcodes
- 7 interrupt servo tests; HALT bug verified; EI-delay verified
- Sprites + OAM scan with priority mixing (5 new tests)
- OAM DMA ($FF46): instant copy, bus-readable sources, write-only readback
- CGB phases 0-5: mode plumbing, WRAM/VRAM banking (SVBK/VBK), palette RAM +
  color render path, double speed (KEY1/STOP), HDMA (GDMA + HBlank pacing),
  small regs (IR `$FF56`, PCM `$FF76/$FF77`, post-boot palettes)
- Playable minifb frontend (4× window, keyboard map, 60fps pacing)
- Disassembler tool (`desktop`: `disasm <rom> <addr> <count>`)

### Active
- CGB phase 6 (in progress): `cgb_sound` 12/12 and `dmg_sound` 12/12 via a
  mode-aware APU (CGB wave-RAM current-byte access, DMG-only retrigger
  corruption, CGB length-counter power semantics, corrected wave timer
  domain). `cgb-acid2` and `dmg-acid2` are automated pixel-diff gates
  against vendored references; both fail, localised to sprite bands.
- PPU refinements (mode-3 variable length, VRAM/OAM blocking)
- Frontend refinements (save states, frame pacing options)

### Blocked
- mem_timing (3 fail — now in scope, see Next Move; needs access phases)

## Layout (Cargo workspace)

- `spelpojk` (root): portable core — CPU/APU/PPU/timer/mappers, pure-Rust
  deps only (`bitflags`, `enum_dispatch`, `thiserror`). Builds for
  `wasm32-unknown-unknown`. The core never touches platform I/O (no
  filesystem, wall clock, devices, or env): hosts cross the boundary
  as data (framebuffer/audio out, buttons in, battery bytes) or via
  injected traits (`RealTimeClock` through `Engine::set_clock`,
  defaulting to `FrozenClock`).
- `desktop/`: native frontends (`tui` debugger, `screenshot`, `disasm`) plus a
  `platform` library with the OS-backed wrappers the core defines but
  never implements (`SystemClock`, file-backed battery persistence).
  Owns all OS/UI dependencies (`pixels`/`winit`, `cpal`).
- `wasm/`: `wasm-bindgen` bridge (`Engine`: frame step, BGR555/RGBA
  video, buttons, 44.1 kHz audio drain, host-driven RTC, battery bytes,
  rumble state). Fallible construction (`Engine::try_new`).

## Commands
- `cargo run -p spelpojk-desktop --bin tui <rom>` — debugger (video + terminal)
- `cargo run -p spelpojk-desktop --bin disasm <rom> <addr> <count>`
- `cargo build -p spelpojk-wasm --target wasm32-unknown-unknown`
- `cargo test -p spelpojk --lib ppu` — PPU unit tests
- `cargo test -p spelpojk --test blargg_*` — Blargg test suites

## Next Move
- M-cycle access phases (the mem_timing project): per-opcode
  internal/read/write sequences (Gekkio tables), per-M-cycle subsystem
  interleave, PPU VRAM/OAM contention. Phase 0 done (no phantom
  bus reads; fetch reads exactly its operands).
  Tests now drive this from three directions: Blargg `mem_timing`
  (times out), `mem_timing2` (per-instruction failure list), and 51
  Mooneye acceptance ROMs, of which 16 pass. `oam_dma_timing` fails
  while `oam_dma/basic` passes — the transfer is right, its duration
  is not — and only the 16384 Hz timer rate passes, pointing at TIMA
  as its own accumulator rather than a falling bit of DIV.
- PPU refinements (mode-3 variable length). `dmg-acid2` and
  `cgb-acid2` are now automated pixel gates and fail localised to
  sprite bands, which is a sharper target than "refinements".
- Save states

## Clippy triage (91 -> 18 warnings, all remaining accepted)

Fixed: all sign/truncation casts (explicit conversions, `overflowing_*`
ALU, `to_le_bytes` splits, `try_from` in tests/tools), `TileFetch`
params struct, heap `Framebuffer`, `Default`, `map_or`/`is_ok_and`,
inline format args, wildcard/unused imports, nested-item placement,
`let-else`, reference iteration, doc sections.
Deliberate allows with justification comments: wrapping test-ROM
patterns, licensee-table duplicate arms (every code listed explicitly),
half-borrow nibble test (clearer than `trailing_zeros`), float→int
audio sample scaling (range-checked by construction).
Accepted as warnings (fixing costs more than it buys): `APU`/`CPU`/`PPU`
renames (public API churn), `too_many_lines` on opcode dispatch and
lookup tables (splitting risks behavior), `excessive_bools` bitflags
refactors, dead header/metadata types (future ROM-info API), guarded
`Duration` subtraction, `Iterator`-on-`Copy` encoding helper.