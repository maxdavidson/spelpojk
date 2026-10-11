//! Blargg OAM corruption bug tests (`oam_bug`).
//!
//! The OAM corruption bug is DMG-specific hardware behaviour: a 16-bit
//! increment or decrement of a value in $FE00-$FEFF early in a visible
//! scanline copies OAM bytes around. It does not exist on CGB, and the
//! suite's own readme says so, so these run in DMG mode even though the
//! ROMs carry a CGB flag that would otherwise auto-boot them as CGB.
//!
//! Not emulated yet, so these are expected to fail until it is: the gap is
//! the same family as the instant OAM DMA, both being PPU/OAM timing.
//! Each single ROM is its own `#[test]` so they run in parallel.

mod common;

blargg_tests_in! {
  spelpojk::SystemMode::Dmg =>
  oam_bug_1_lcd_sync: "tests/roms/blargg/oam_bug_singles/1-lcd_sync.gb",
  oam_bug_2_causes: "tests/roms/blargg/oam_bug_singles/2-causes.gb",
  oam_bug_3_non_causes: "tests/roms/blargg/oam_bug_singles/3-non_causes.gb",
  oam_bug_4_scanline_timing:
    "tests/roms/blargg/oam_bug_singles/4-scanline_timing.gb",
  oam_bug_5_timing_bug: "tests/roms/blargg/oam_bug_singles/5-timing_bug.gb",
  oam_bug_6_timing_no_bug: "tests/roms/blargg/oam_bug_singles/6-timing_no_bug.gb",
  oam_bug_7_timing_effect:
    "tests/roms/blargg/oam_bug_singles/7-timing_effect.gb",
  oam_bug_8_instr_effect:
    "tests/roms/blargg/oam_bug_singles/8-instr_effect.gb",
}
