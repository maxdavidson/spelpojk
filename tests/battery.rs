//! Battery persistence: save/load round-trips through the Emulator
//! API, gated on the BATTERY header flag.

use spelpojk::Emulator;

/// 32 KiB ROM with MBC1 + RAM + battery, 8 KiB RAM, valid checksum.
fn battery_rom() -> Vec<u8> {
  let mut rom = vec![0u8; 32 * 1024];
  rom[0x0147] = 0x03; // MBC1 + RAM + battery
  rom[0x0148] = 0x00; // 2 banks (32 KiB)
  rom[0x0149] = 0x02; // 1 RAM bank (8 KiB)
  let mut checksum: u8 = 0;
  for &byte in &rom[0x0134..=0x014C] {
    checksum = checksum.wrapping_sub(byte).wrapping_sub(1);
  }
  rom[0x014D] = checksum;
  rom
}

fn sav_path(tag: &str) -> std::path::PathBuf {
  let mut p = std::env::temp_dir();
  p.push(format!("spelpojk-battery-{tag}-{}.sav", std::process::id()));
  let _ = std::fs::remove_file(&p);
  p
}

#[test]
fn battery_round_trip() {
  let path = sav_path("roundtrip");
  let mut emu = Emulator::new(battery_rom());
  // Enable RAM, then write through the bus so gating applies.
  emu.write(0x0000, 0x0A);
  for i in 0..16u16 {
    emu.write(0xA000 + i, 0xA0 + i as u8);
  }
  emu.save_battery(&path).expect("save must succeed");
  assert!(path.exists());

  let mut emu2 = Emulator::new(battery_rom());
  // Fresh RAM reads $00 before the load (enabled? no: gated).
  emu2.write(0x0000, 0x0A);
  assert_eq!(emu2.read(0xA000), 0x00);
  emu2.load_battery(&path).expect("load must succeed");
  for i in 0..16u16 {
    assert_eq!(emu2.read(0xA000 + i), 0xA0 + i as u8, "ram[{i:#04X}]");
  }
  let _ = std::fs::remove_file(&path);
}

#[test]
fn missing_file_is_noop() {
  let path = sav_path("missing");
  let mut emu = Emulator::new(battery_rom());
  emu.load_battery(&path).expect("missing file must be Ok");
}

#[test]
fn no_battery_no_file() {
  // Mapper None, no RAM, no battery: save writes nothing.
  let mut rom = vec![0u8; 32 * 1024];
  rom[0x0147] = 0x00;
  rom[0x0148] = 0x00;
  let mut checksum: u8 = 0;
  for &byte in &rom[0x0134..=0x014C] {
    checksum = checksum.wrapping_sub(byte).wrapping_sub(1);
  }
  rom[0x014D] = checksum;
  let path = sav_path("nobattery");
  let emu = Emulator::new(rom);
  emu.save_battery(&path).expect("save must succeed");
  assert!(!path.exists());
}
