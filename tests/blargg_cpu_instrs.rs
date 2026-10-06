//! Blargg CPU instruction tests (`cpu_instrs`).
//!
//! Each of the 11 sub-test ROMs runs as its own `#[test]`, so they execute
//! in parallel under `cargo test`.

mod common;

blargg_tests! {
  cpu_01_special: "tests/roms/blargg/cpu_instrs_individual/01-special.gb",
  cpu_02_interrupts: "tests/roms/blargg/cpu_instrs_individual/02-interrupts.gb",
  cpu_03_op_sp_hl: "tests/roms/blargg/cpu_instrs_individual/03-op sp,hl.gb",
  cpu_04_op_r_imm: "tests/roms/blargg/cpu_instrs_individual/04-op r,imm.gb",
  cpu_05_op_rp: "tests/roms/blargg/cpu_instrs_individual/05-op rp.gb",
  cpu_06_ld_r_r: "tests/roms/blargg/cpu_instrs_individual/06-ld r,r.gb",
  cpu_07_jr_jp_call_ret_rst: "tests/roms/blargg/cpu_instrs_individual/07-jr,jp,call,ret,rst.gb",
  cpu_08_misc_instrs: "tests/roms/blargg/cpu_instrs_individual/08-misc instrs.gb",
  cpu_09_op_r_r: "tests/roms/blargg/cpu_instrs_individual/09-op r,r.gb",
  cpu_10_bit_ops: "tests/roms/blargg/cpu_instrs_individual/10-bit ops.gb",
  cpu_11_op_a_hl: "tests/roms/blargg/cpu_instrs_individual/11-op a,(hl).gb",
}
