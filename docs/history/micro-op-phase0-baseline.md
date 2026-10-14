# Micro-op CPU: phase 0 baseline

Recorded at HEAD f4f252b with `cargo test --workspace --no-fail-fast`. Re-recorded
in the core audit (see `docs/history/core-audit-plan.md`, step 1). The earlier record
cited commit c8d9afc, which is not in this repo, and its counts did not match
the suite.

Totals: 268 tests, 222 passing, 46 failing.

| Suite | Passed | Failed |
|---|---|---|
| unit tests (core) | 121 | 0 |
| unit tests (mcp) | 15 | 0 |
| tests/battery.rs | 4 | 0 |
| tests/blargg_cgb_sound.rs | 12 | 0 |
| tests/blargg_cpu_instrs.rs | 11 | 0 |
| tests/blargg_dmg_sound.rs | 12 | 0 |
| tests/blargg_instr_timing.rs | 1 | 0 |
| tests/blargg_mem_timing.rs | 0 | 3 |
| tests/blargg_mem_timing2.rs | 0 | 3 |
| tests/blargg_oam_bug.rs | 2 | 6 |
| tests/cgb_acid2.rs | 1 | 0 |
| tests/dmg_acid2.rs | 1 | 0 |
| tests/hdma.rs | 9 | 0 |
| tests/mooneye.rs | 18 | 34 |
| tests/oam_dma.rs | 4 | 0 |
| tests/small_regs.rs | 5 | 0 |
| tests/system_mode.rs | 4 | 0 |
| tests/test_rom_read.rs | 1 | 0 |
| tests/mcp_stdio.rs | 1 | 0 |

Failing tests:

- `blargg_mem_timing`: mem_01_read_timing, mem_02_write_timing, mem_03_modify_timing
- `blargg_mem_timing2`: mem2_01_read_timing, mem2_02_write_timing, mem2_03_modify_timing
- `blargg_oam_bug`: oam_bug_1_lcd_sync, oam_bug_2_causes, oam_bug_4_scanline_timing, oam_bug_5_timing_bug, oam_bug_7_timing_effect, oam_bug_8_instr_effect
- `mooneye` (34): add_sp_e_timing, call_timing, call_timing2, call_cc_timing, call_cc_timing2, di_timing, div_write, halt_ime1_timing2, jp_timing, jp_cc_timing, ld_hl_sp_e_timing, oam_dma_reg_read, oam_dma_restart, oam_dma_timing, pop_timing, ppu_intr_1_2_timing, ppu_intr_2_0_timing, ppu_intr_2_oam_ok_timing, ppu_intr_2_mode3_timing, ppu_intr_2_mode0_timing, ppu_intr_2_mode0_timing_sprites, push_timing, ret_timing, ret_cc_timing, reti_timing, rst_timing, tim00, tim01_div_trigger, tim10, tim10_div_trigger, tim11, tima_reload, tima_write_reloading, tma_write_reloading

## Wasm frame time

Recorded with `npm run bench:wasm` (in `web/`) at HEAD 2346a13, release wasm,
run under node v26.11.1. The script runs 60 warm-up frames, then times 600
frames of `core/tests/roms/dmg-acid2.gb` through `tick_to_vblank`.

- Median: 0.90 to 0.92 ms per frame over three runs.
- Mean: 0.91 to 0.93 ms per frame.

This is a V8 baseline, not a browser number. The phase 3 gate compares against
it, so re-run the same command on the same machine for the comparison.
