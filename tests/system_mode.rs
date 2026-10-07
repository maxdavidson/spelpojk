//! Hardware mode selection: header-flag auto-detection plus the
//! `with_mode` override (like the hardware boot choice).

use spelpojk::{Emulator, SystemMode};

/// 32 KiB ROM with a valid header and the given CGB flag.
fn mode_rom(cgb_flag: u8) -> Vec<u8> {
  let mut rom = vec![0u8; 32 * 1024];
  rom[0x0143] = cgb_flag;
  rom[0x0147] = 0x00; // Mapper None
  rom[0x0148] = 0x00; // 2 banks (32 KiB)
  let mut checksum: u8 = 0;
  for &byte in &rom[0x0134..=0x014C] {
    checksum = checksum.wrapping_sub(byte).wrapping_sub(1);
  }
  rom[0x014D] = checksum;
  rom
}

#[test]
fn auto_detects_mode_from_header() {
  assert_eq!(Emulator::new(mode_rom(0x00)).mode(), SystemMode::Dmg);
  assert_eq!(Emulator::new(mode_rom(0x80)).mode(), SystemMode::Cgb);
  assert_eq!(Emulator::new(mode_rom(0xC0)).mode(), SystemMode::Cgb);
}

#[test]
fn override_selects_either_mode() {
  assert_eq!(
    Emulator::with_mode(mode_rom(0x00), SystemMode::Cgb)
      .expect("valid ROM")
      .mode(),
    SystemMode::Cgb
  );
  assert_eq!(
    Emulator::with_mode(mode_rom(0xC0), SystemMode::Dmg)
      .expect("valid ROM")
      .mode(),
    SystemMode::Dmg
  );
}
