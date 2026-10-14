//! Blargg OAM corruption bug tests (`oam_bug`).
//!
//! The OAM corruption bug is DMG-specific hardware behaviour: a 16-bit
//! increment or decrement of a value in $FE00-$FEFF early in a visible
//! scanline copies OAM bytes around. It does not exist on CGB, and the
//! suite's own readme says so, so these run in DMG mode even though the
//! ROMs carry a CGB flag that would otherwise auto-boot them as CGB.
//!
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
  oam_bug_8_instr_effect:
    "tests/roms/blargg/oam_bug_singles/8-instr_effect.gb",
}

/// `7-timing_effect` prints a 525-byte OAM dump for each of the 20 timings
/// that corrupt, and its text output to cart RAM has no bounds check: 20
/// dumps run past $BFFF into the copy of its own code at $C000, so the ROM
/// crashes before its CRC check (on hardware too; the CRC must have been
/// taken without the cart-RAM output). So this patches the cart-RAM text
/// routine to return at once and reads the verdict from the status at
/// $A000, which the exit code writes. The screen output and the CRC over
/// it are untouched.
#[test]
fn oam_bug_7_timing_effect() {
  /// ROM offset of the cart-RAM text routine (copied to $C3E7).
  const TEXT_OUT: usize = 0x43E7;
  let mut rom =
    include_bytes!("roms/blargg/oam_bug_singles/7-timing_effect.gb").to_vec();
  assert_eq!(&rom[TEXT_OUT..TEXT_OUT + 4], &[0xE5, 0xF5, 0xFA, 0x83]);
  rom[TEXT_OUT] = 0xC9; // RET
  let mut emu = spelpojk::Engine::try_new_with_options(
    rom,
    &spelpojk::EngineOptions { mode: Some(spelpojk::SystemMode::Dmg) },
  )
  .unwrap();
  for _ in 0..common::ROM_BUDGET_CHUNKS {
    emu.tick_cycles(100_000);
    let signed = [emu.read(0xA001), emu.read(0xA002), emu.read(0xA003)];
    if signed != [0xDE, 0xB0, 0x61] {
      continue;
    }
    match emu.read(0xA000) {
      0x80 => {}
      0x00 => return,
      status => panic!("oam_bug_7_timing_effect failed: status {status:02X}"),
    }
  }
  panic!("oam_bug_7_timing_effect timed out");
}
