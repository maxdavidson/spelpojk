# Micro-op CPU: phase 0 baseline

Recorded at HEAD after the STOP length change (c8d9afc), with `cargo test --workspace --no-fail-fast`.

Each suite lists its pass and fail counts; failing tests are named.

## unittests
- passed: 106, failed: 0

## tests/battery.rs
- passed: 3, failed: 0

## tests/blargg_cgb_sound.rs
- passed: 12, failed: 0

## tests/blargg_cpu_instrs.rs
- passed: 11, failed: 0

## tests/blargg_dmg_sound.rs
- passed: 12, failed: 0

## tests/blargg_instr_timing.rs
- passed: 1, failed: 0

## tests/blargg_mem_timing.rs
- passed: 0, failed: 3
- failing: mem_02_write_timing, mem_01_read_timing, mem_03_modify_timing

## tests/blargg_mem_timing2.rs
- passed: 0, failed: 3
- failing: mem2_02_write_timing, mem2_01_read_timing, mem2_03_modify_timing

## tests/blargg_oam_bug.rs
- passed: 2, failed: 6
- failing: oam_bug_2_causes, oam_bug_1_lcd_sync, oam_bug_5_timing_bug, oam_bug_4_scanline_timing, oam_bug_8_instr_effect, oam_bug_7_timing_effect

## tests/cgb_acid2.rs
- passed: 1, failed: 0

## tests/dmg_acid2.rs
- passed: 1, failed: 0

## tests/hdma.rs
- passed: 9, failed: 0

## tests/mooneye.rs
- passed: 18, failed: 34
- failing: add_sp_e_timing, call_timing2, call_cc_timing, div_write, di_timing, halt_ime1_timing2, call_timing, jp_cc_timing, jp_timing, ld_hl_sp_e_timing, call_cc_timing2, oam_dma_reg_read, pop_timing, oam_dma_timing, ppu_intr_1_2_timing, ppu_intr_2_0_timing, ppu_intr_2_oam_ok_timing, ppu_intr_2_mode3_timing, oam_dma_restart, ret_timing, tim00, ppu_intr_2_mode0_timing_sprites, reti_timing, rst_timing, push_timing, ppu_intr_2_mode0_timing, tim10, tim10_div_trigger, tim11, ret_cc_timing, tima_reload, tim01_div_trigger, tima_write_reloading, tma_write_reloading

## tests/oam_dma.rs
- passed: 4, failed: 0

## tests/small_regs.rs
- passed: 5, failed: 0

## tests/system_mode.rs
- passed: 4, failed: 0

## tests/test_rom_read.rs
- passed: 1, failed: 0

## unittests
- passed: 3, failed: 0

## tests/mcp_stdio.rs
- passed: 1, failed: 0

