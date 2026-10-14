# Mooneye Test Suite — licence and provenance

GPLv3+. Copyright (C) 2014-2020 Joonas Javanainen
<joonas.javanainen@gmail.com>. See the `LICENSE` file in the upstream
repository: https://github.com/Gekkio/mooneye-test-suite

**This is a copyleft licence, unlike the Blargg ROMs in `../blargg/`
(which state no licence at all).** Linking or distributing these ROMs
with a non-GPL project has implications the Blargg set does not. They
are vendored here for local testing only; treat any redistribution as
needing its own review.

## What was vendored

The upstream repository ships **sources only** (built with `wla-dx`),
so these ROMs came from a third-party mirror
(`yusenthebot/gameboy-emu`, `roms/mooneye/acceptance/`) rather than from
an official build. They are not byte-identical to the official release.

ROMs missing from that mirror come from the official release
`mts-20240926-1737-443f6e1` (https://gekkio.fi/files/mooneye-test-suite/):
`boot_div-dmgABCmgb`, `boot_hwio-dmgABCmgb`, `boot_regs-dmgABC`,
`interrupts/ie_push`, `oam_dma_start`, `oam_dma/sources-GS`, `rapid_di_ei`,
`serial/boot_sclk_align-dmgABCmgb`, `timer/rapid_toggle`,
`ppu/hblank_ly_scx_timing-GS`, `ppu/lcdon_timing-GS`,
`ppu/lcdon_write_timing-GS`, `ppu/stat_lyc_onoff` and
`ppu/vblank_stat_intr-GS`. Every DMG ABC acceptance test in that release is
vendored; the boot tests for other models (dmg0, MGB, SGB, SGB2) are not.

`acceptance/` holds the hardware-accurate subset. The `emulator-only/`
(MBC banking) and `manual-only/` suites are not vendored: the first is
a mapper concern and the second needs human judgement.

## How the suite reports

Not text. A test loads its result into B, C, D, E, H and L and executes
`ld b,b` (opcode `$40`) — a no-op real code never emits — then halts.
The signature is Fibonacci on success (3, 5, 8, 13, 21, 34) and `$42`
in every register on failure.

The core counts breakpoints and stops there; it does not interpret the
registers. See `Engine::debug_magic_breakpoints`.
