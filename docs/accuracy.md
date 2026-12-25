# Accuracy

What the core is tested against, the results, the timing constants that
were fitted to tests rather than derived, and what is not modelled.

## Test suites

### In `cargo test`

`cargo test --release -p spelpojk-core` runs the unit tests and the vendored
ROMs under `core/tests/roms/`. Everything passes. (The Mooneye suite is not
vendored — it is GPLv3+ — so `mooneye.rs` skips itself unless its ROMs are
placed under the gitignored `core/tests/roms-local/`; see
[`core/tests/roms/mooneye/README.md`](core/tests/roms/mooneye/README.md).)

| Suite | Test file | Notes |
|---|---|---|
| Blargg `cpu_instrs`, `instr_timing` | `blargg_cpu_instrs.rs`, `blargg_instr_timing.rs` | Serial output |
| Blargg `mem_timing`, `mem_timing2` | `blargg_mem_timing*.rs` | |
| Blargg `dmg_sound`, `cgb_sound` | `blargg_dmg_sound.rs`, `blargg_cgb_sound.rs` | Cart-RAM output |
| Blargg `oam_bug` | `blargg_oam_bug.rs` | Forced to DMG. `7-timing_effect` runs with its cart-RAM text routine patched out: its output overruns cart RAM into its own code, on hardware too, so the ROM's exit status is read instead. |
| Blargg `halt_bug`, `interrupt_time` | `blargg_screen.rs` | Golden screen hashes |
| dmg-acid2, cgb-acid2 | `dmg_acid2.rs`, `cgb_acid2.rs` | Pixel-exact against the reference frames |

### Opt-in, or run by hand

These suites are not vendored. They are run from downloaded releases with
local runners; making them an opt-in test target is the next step. Their
results change with the core, so they are not recorded here; run them to
see the current state.

| Suite | Source | Result | How it is judged |
|---|---|---|---|
| Mooneye acceptance (DMG ABC subset) | `mooneye.rs`, ROMs placed under `core/tests/roms-local/mooneye/` | every test for the modelled hardware passes | Fibonacci registers at `ld b,b` |
| Mooneye, full release | [gekkio.fi](https://gekkio.fi/files/mooneye-test-suite/) | acceptance: every test for the modelled hardware (the rest are boot tests for dmg0, MGB, SGB, SGB2); emulator-only: all pass | Fibonacci registers at `ld b,b` |
| Gambatte hwtests | [c-sp/game-boy-test-roms](https://github.com/c-sp/game-boy-test-roms) v7.0 | most runs pass (DMG and CGB) | After 15 frames, hex digits on screen against the glyphs in Gambatte's `testrunner.cpp`, or silence for `outaudio` tests |
| Mealybug Tearoom | same collection | some pass (DMG) | Screenshot against `*_dmg_blob.png` |

Gambatte's CGB runs of DMG-only cartridges need compatibility mode and are
skipped. The CGB references for Mealybug are compatibility-mode screenshots
too.

## Fitted constants

These values come from making a suite pass, not from a hardware document or
a derivation. Each passes everything above. A better model of the
underlying hardware may replace several at once, most likely the 2-dot
phase between the CPU and the PPU (see "Known gaps"). Change one only with
the tests that pin it.

| Constant | Where | Value | Pinned by |
|---|---|---|---|
| STAT mode-bit lag behind the internal mode | `ppu.rs` (`vlag`) | 1 dot DMG, 2 CGB | Mooneye `intr_2_mode0_timing_sprites` and the `intr_2` set (DMG); Gambatte sprite tests (CGB) |
| Lock end after mode 3 | `ppu.rs` (`lock_end`) | end + 4 | Mooneye `lcdon_timing`, `lcdon_write_timing` |
| Pipeline start | `ppu.rs` (`dot == 84`) | dot 84 | Base mode-3 length of 172 dots (`intr_2_mode0_timing`) |
| Window start stall | `fifo.rs` (`stall = 2`) | 2 dots | Gambatte `window/m2int_*_m3stat` |
| LCD colouring delay | `fifo.rs` (`DELAY = 7`) | 7 dots | Mealybug `m3_bgp_change` |
| Line 0 mode-2 interrupt | `ppu.rs` (`mode2_start`) | 4 dots late | Mealybug `m3_bgp_change` line 0; Mooneye `intr_1_2_timing`, `vblank_stat_intr` |
| STAT mode-1 source | `ppu.rs` (`vbl_irq`) | 4 dots into line 144 | Mooneye `intr_1_2_timing` |
| DMG boot counter | `timer.rs` | `$ABCF` | Mooneye `boot_div-dmgABCmgb` (M-cycle) and `boot_sclk_align-dmgABCmgb` (T-cycle) |
| Serial edge offset | `serial.rs` | counter + 2 | Gambatte `serial/*`, Mooneye `boot_sclk_align` |
| TAC enable glitch | `timer.rs` | DMG only | Mooneye `rapid_toggle`; Gambatte `tima/tc0x_1stopstart_offset2` (CGB) |
| VRAM DMA overhead | `memory/dma.rs` (`add_dma_stall`) | 2 M-cycles a transfer | Gambatte `dma/gdma_cycles_*` |
| Speed-switch halt | `cpu/step.rs` | 0x20008 / 4 - 1 M-cycles | Gambatte `speedchange/*` |
| Square channel start delay | `apu/channel.rs` | 8 T-cycles | Gambatte `sound/ch1_duty*` |
| CGB WRAM bank swap during OAM DMA | `bus/dma.rs` (`dma_wram_address`) | reads `$D000`→bank 0, writes `$C000`→switchable | Gambatte `oamdma/*busypop*`, `*busypush*` |

## Known gaps

- **CPU/PPU phase.** SameBoy lands DMG writes to LCDC, the palettes and SCX
  2 dots before the M-cycle boundary (SCY 1 dot). Matching that means
  running the PPU 2 dots out of phase with the CPU, which would re-fit most
  of the PPU constants above. It is the likely fix for Mealybug's mid-line
  LCDC, SCX, SCY and WX tests.
- **CGB compatibility mode** (a CGB running a DMG cartridge) is not
  modelled. It blocks Mooneye `misc/` and Gambatte's CGB runs of DMG
  cartridges.
- **OAM DMA on CGB:** Gambatte's conflict model (bank selection from the DMA
  page's bit 4, VRAM-source reads clearing OAM) is only partly ported.
- **HDMA:** interactions with HALT, speed switches and LCD on/off are
  incomplete (Gambatte `dma/hdma_late_*`).
- **APU:** trigger timing on a running channel is not exact.
- **CGB object priority** is always by OAM index; OPRI (`$FF6C`) reads
  back but has no effect.
- **Other models:** DMG0, MGB, SGB and AGB differences are not modelled.
