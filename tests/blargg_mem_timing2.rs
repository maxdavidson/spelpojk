//! Blargg CPU memory access timing tests, second series (`mem_timing-2`).
//!
//! Same contract as `mem_timing`: which cycle of each instruction the CPU
//! accesses memory, checked through the timer. Requires exact instruction
//! timing, which is not complete yet, so these fail the same way the
//! first series does — but they report a per-instruction failure list
//! rather than timing out, which makes them the sharper of the two.
//!
//! The ROMs carry a CGB flag, so auto-detect boots them as CGB. That
//! matches how the first series is run.

mod common;

blargg_tests! {
  mem2_01_read_timing:
    "tests/roms/blargg/mem_timing2_singles/01-read_timing.gb",
  mem2_02_write_timing:
    "tests/roms/blargg/mem_timing2_singles/02-write_timing.gb",
  mem2_03_modify_timing:
    "tests/roms/blargg/mem_timing2_singles/03-modify_timing.gb",
}
