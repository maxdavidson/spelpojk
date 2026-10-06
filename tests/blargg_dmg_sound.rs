//! Blargg DMG sound (APU) tests (`dmg_sound`).
//!
//! Each of the 12 sub-test ROMs is its own `#[test]` so they run in parallel.
//! These exercise the APU, which is not complete yet; the ROMs currently hang
//! (zero serial output) and time out against the cycle ceiling.

mod common;

blargg_tests! {
  sound_01_registers: "tests/roms/blargg/dmg_sound_singles/01-registers.gb",
  sound_02_len_ctr: "tests/roms/blargg/dmg_sound_singles/02-len ctr.gb",
  sound_03_trigger: "tests/roms/blargg/dmg_sound_singles/03-trigger.gb",
  sound_04_sweep: "tests/roms/blargg/dmg_sound_singles/04-sweep.gb",
  sound_05_sweep_details: "tests/roms/blargg/dmg_sound_singles/05-sweep details.gb",
  sound_06_overflow_on_trigger: "tests/roms/blargg/dmg_sound_singles/06-overflow on trigger.gb",
  sound_07_len_sweep_period_sync: "tests/roms/blargg/dmg_sound_singles/07-len sweep period sync.gb",
  sound_08_len_ctr_during_power: "tests/roms/blargg/dmg_sound_singles/08-len ctr during power.gb",
  sound_09_wave_read_while_on: "tests/roms/blargg/dmg_sound_singles/09-wave read while on.gb",
  sound_10_wave_trigger_while_on: "tests/roms/blargg/dmg_sound_singles/10-wave trigger while on.gb",
  sound_11_regs_after_power: "tests/roms/blargg/dmg_sound_singles/11-regs after power.gb",
  sound_12_wave_write_while_on: "tests/roms/blargg/dmg_sound_singles/12-wave write while on.gb",
}
