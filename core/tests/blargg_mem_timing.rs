//! Blargg CPU memory access timing tests (`mem_timing`).
//!
//! Checks on which cycle of each instruction the CPU accesses memory. Each of
//! the 3 sub-test ROMs is its own `#[test]` so they run in parallel. These
//! require exact instruction timing, which is not complete yet; the ROMs
//! currently time out against the cycle ceiling.

mod common;

blargg_tests! {
  mem_01_read_timing: "tests/roms/blargg/mem_timing_singles/01-read_timing.gb",
  mem_02_write_timing: "tests/roms/blargg/mem_timing_singles/02-write_timing.gb",
  mem_03_modify_timing: "tests/roms/blargg/mem_timing_singles/03-modify_timing.gb",
}
