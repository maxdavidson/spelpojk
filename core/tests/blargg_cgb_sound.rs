//! Blargg CGB sound (APU) tests (`cgb_sound`).
//!
//! Each of the 12 sub-test ROMs is its own `#[test]` so they run in parallel.
//! The ROMs carry the CGB-required header flag, so `Engine::try_new` boots them in
//! CGB mode; they report via cartridge RAM ($A000 status / $A004 text), the
//! same channel the `dmg_sound` singles use.

mod common;

blargg_tests! {
  cgb_sound_01_registers: "tests/roms/blargg/cgb_sound_singles/01-registers.gb",
  cgb_sound_02_len_ctr: "tests/roms/blargg/cgb_sound_singles/02-len ctr.gb",
  cgb_sound_03_trigger: "tests/roms/blargg/cgb_sound_singles/03-trigger.gb",
  cgb_sound_04_sweep: "tests/roms/blargg/cgb_sound_singles/04-sweep.gb",
  cgb_sound_05_sweep_details: "tests/roms/blargg/cgb_sound_singles/05-sweep details.gb",
  cgb_sound_06_overflow_on_trigger: "tests/roms/blargg/cgb_sound_singles/06-overflow on trigger.gb",
  cgb_sound_07_len_sweep_period_sync: "tests/roms/blargg/cgb_sound_singles/07-len sweep period sync.gb",
  cgb_sound_08_len_ctr_during_power: "tests/roms/blargg/cgb_sound_singles/08-len ctr during power.gb",
  cgb_sound_09_wave_read_while_on: "tests/roms/blargg/cgb_sound_singles/09-wave read while on.gb",
  cgb_sound_10_wave_trigger_while_on: "tests/roms/blargg/cgb_sound_singles/10-wave trigger while on.gb",
  cgb_sound_11_regs_after_power: "tests/roms/blargg/cgb_sound_singles/11-regs after power.gb",
  cgb_sound_12_wave: "tests/roms/blargg/cgb_sound_singles/12-wave.gb",
}
