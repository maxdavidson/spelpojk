# Game Boy Color support plan

## Goal and non-goals

Play CGB games (Crystal/Yellow-class: MBC3/5 + RTC/battery already done)
while keeping every DMG suite green. Acceptance: `cgb-acid2` (MIT,
vendor like dmg-acid2), Blargg `cgb_sound` singles, all existing suites
unchanged. Non-goals: SGB, boot-ROM execution (still boot at `$0100`
with post-boot state), link cable/printer, motion sensor, CGB APU quirks
beyond PCM regs (unless `cgb_sound` demands them).

## Key design decisions (made now, implemented in phases)

- **Mode lives in one place.** New `SystemMode { Dmg, Cgb }`; `Engine::new`
  auto-detects from the header CGB flag (`0x80`/`0xC0` → CGB, else DMG),
  plus a `with_mode` override (matches hardware boot choice; needed for
  testing DMG-mode on CGB ROMs). DMG render/audio paths stay byte-for-byte
  as today behind the mode flag.
- **Double speed goes through the time module.** In double-speed mode
  1 M-cycle = 2 T-cycles, so `MCycles::as_t` takes the speed. Everything
  downstream (PPU dots, DIV, APU wave timer) counts master clocks and is
  therefore *automatically* correct — only the CPU boundary changes.
  This is the payoff for the M/T-cycle split.
- **Banking is additive.** VRAM becomes `[bank0, bank1]`, WRAM bank 1
  becomes `[u8; 8 banks]`-equivalent; bank 0 selected reads exactly today's
  bytes, so DMG behavior is untouched by construction.
- **Palettes ride alongside, not instead.** CGB palette RAM (8 BG + 8 OBJ
  × 4 colors, BCPS/BCPD + OCPS/OCPD with auto-increment) feeds the same
  `map_pixel` return shape; DMG BGP/OBP path preserved for DMG mode.

## Phases (dependency order)

### 0. Mode plumbing (no behavior change) ✅ done
`SystemMode`, header-flag detection, `with_mode` override, CGB post-boot
register state (A=0x11 et al. per Gameboy Doctor reference). DMG boot
bit-identical (full suite green as the gate). Tests: synthetic header
modes + post-boot state asserts.

### 1. WRAM/VRAM banking ✅ done
SVBK (`$FF70`, value 0 maps to bank 1) and VBK (`$FF4F` bit 0). Pure
memory routing; bank-0-selected behavior identical to today. Tests:
synthetic bank-switch read/write isolation per bank.

### 2. Palettes + color render path ✅ done
Palette RAM + auto-increment regs; BG map attributes (palette, bank,
flip, priority) and sprite attributes (palette, bank) threaded through
`map_pixel`/sprite pass; framebuffer already BGR555 so no output change.
DMG path preserved. Tests: synthetic attribute/palette unit tests, then
`dmg-acid2` still green as the no-regression gate.

Notes from implementation: the tile-map attribute bytes are a second map
in **VRAM bank 1 at the same offset** as the map ($9800/$9C00), not past
$2000 in bank 0 — the PPU reads them with `vram_at(1, map_off)`. Palette
auto-increment advances on **writes only**. CGB sprite priority needs
both flags: OAM bit 7 *or* the BG map's own priority attribute, gated on
the LCDC bit 0 master-priority bit.

### 3. Double speed ✅ done
KEY1 (`$FF4D`) + STOP handshake in the `Stop` arm (currently a stub that
only clears IME); speed factor into `as_t`. Timer/DIV/APU need no changes
(master-clock domain). Tests: STOP-handshake unit tests (armed/disarmed,
IME interaction), _ DMG timing suites green in both speeds.

Implementation: `Speed` lives in the time module; `MCycles::as_t` takes
it (2 T-cycles per M-cycle when doubled) and `TCycles::cpu_scaled` feeds
the CPU-clock timer. KEY1 bit 0 is the writable arm flag, bit 7 the
read-only speed; `Memory::perform_speed_switch` runs the handshake and
the `Stop` arm calls it. The 2050-M-cycle CPU freeze after a switching
STOP is not modeled (DIV does not tick, VRAM/OAM lock during it) —
a follow-up.

### 4. HDMA (general + HBlank) ✅ done
HDMA1-5 (`$FF51`-`$FF55`): GDMA stalls the CPU, HDMA drips 16 bytes per
HBlank via a PPU hook in mode 0. Depends on phases 1-2 (banks exist) and
the mode machine. Tests: synthetic transfers incl. HBlank pacing, then
real-game gfx streaming (Crystal intro) by screenshot.

Implementation: an `Hdma` controller struct in `memory.rs` owns the bookkeeping
(masked source/destination, `blocks_done`/`blocks_remaining`, active/terminated
flags, an HBlank-pending latch). GDMA runs synchronously in the bus
(`hdma_write`), reading the source through the bus so ROM/WRAM/SRAM all work;
HBlank pacing is a rising-edge latch in the PPU (one block per visible-line
mode-0 entry, not per tick inside it) that the engine drains, advancing source
and destination sixteen bytes per block. Registers are CGB-only — DMG reads
`$FF51-$FF55` as `$FF` and ignores writes. `tests/hdma.rs` (9 tests) covers
copy, source/destination selection, length encoding, ROM source, masking,
DMG-ignore, HBlank pacing→completion, and manual termination. Real-game
acceptance (Crystal intro screenshot) is deferred with phase 6 — it needs a
commercial ROM, which stays out of the repo.

### 5. Stubs and small regs ✅ done
IR port (`$FF56`, fixed read value), PCM12/34 (`$FF76`/`$FF77`, ~10 lines
from the existing per-channel DAC values), OAM DMA source ranges (same
instant model). CGB post-boot BGP/OBP defaults.

Implementation: RP (`$FF56`) is CGB-only — bit 0 echoes the LED (emitting),
bit 1 is the receiver and reads high when idle, unmapped ($FF) on DMG. PCM12
(`$FF76`) packs ch1 (low nibble) | ch2 (high nibble) and PCM34 (`$FF77`)
ch3 | ch4, read straight from the APU's per-channel 4-bit DACs; read-only,
unmapped ($FF) on DMG. The bus routes `$FF76/$FF77` to a new `APU::pcm`;
`mem` owns RP and primes the post-boot palette defaults (BGP `$FC`, OBP0/OBP1
`$FF`) for both modes. OAM DMA source ranges were already covered by the
instant-copy model (phase 2). `tests/small_regs.rs` (5 tests) covers the
palette defaults, RP echo/gating, PCM read-only/gating, and PCM tracking the
ch2/ch4 DACs.

### 6. Acceptance 🟡 in progress
Vendor `cgb-acid2` + Blargg `cgb_sound`; full matrix (all DMG suites,
dmg-acid2, new CGB suites) green. Stretch: mooneye CGB timing tests.

Status: Blargg `cgb_sound` is vendored (`tests/roms/blargg/cgb_sound_singles/`,
12 singles) and wired into `tests/blargg_cgb_sound.rs` on the shared Blargg
harness (the ROMs carry the CGB-required header flag, so `Engine::new` boots
them in CGB mode). **7/12 pass.** The five failures — `08-len ctr during
power`, `09-wave read while on`, `10-wave trigger while on`, `11-regs after
power`, `12-wave` — all probe *CGB-specific* APU behavior the DMG twins don't:
the wider CGB wave-RAM access window and the channel-register state across
power cycling. The APU is mode-agnostic today, so closing these needs a
mode-aware APU (a scoped follow-up, tracked in the roadmap Blocked section).
Quick mode-blind tweaks regressed `dmg_sound`, so they were reverted rather
than traded away. `cgb-acid2` is a visual gate: vendored and dumped to a
framebuffer image for human review (it reports no PASS/FAIL).

## Ordering rationale

Banking before palettes (tile bank bit needs banked VRAM); render before
speed (visible payoff first, and speed touches the shared time module);
HDMA after the PPU hook surface exists; acceptance last. Double speed
could move earlier (independent) if a target game demands it — Crystal
does, so it stays ahead of HDMA.
