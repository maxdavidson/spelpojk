//! Blargg CPU instruction timing test (`instr_timing`).
//!
//! Measures the cycle count of every instruction (taken and not-taken for
//! conditional branches) against the Game Boy timer.

mod common;

blargg_tests! {
  instr_timing: "tests/roms/blargg/instr_timing.gb",
}
