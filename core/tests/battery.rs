//! Battery persistence through the portable byte-level API: snapshots
//! travel as `Vec<u8>` with no filesystem involved (files are a
//! frontend wrapper's job — see the desktop crate).
mod support;

use spelpojk::Engine;

/// 32 KiB ROM with MBC1 + RAM + battery, 8 KiB RAM, valid checksum.
fn battery_rom() -> Vec<u8> {
  let mut rom = vec![0u8; 32 * 1024];
  rom[0x0147] = 0x03; // MBC1 + RAM + battery
  rom[0x0148] = 0x00; // 2 banks (32 KiB)
  rom[0x0149] = 0x02; // 1 RAM bank (8 KiB)
    support::fix_header_checksum(&mut rom);
  rom
}

#[test]
fn battery_round_trip() {
  let mut emu = Engine::try_new(battery_rom()).expect("valid ROM");
  // Enable RAM, then write through the bus so gating applies.
  emu.write(0x0000, 0x0A);
  for i in 0..16u8 {
    emu.write(0xA000 + u16::from(i), 0xA0 + i);
  }
  let snapshot = emu.save_battery_bytes();
  assert_eq!(snapshot.len(), 0x2000);

  let mut emu2 = Engine::try_new(battery_rom()).expect("valid ROM");
  emu2.write(0x0000, 0x0A);
  assert_eq!(emu2.read(0xA000), 0x00);
  emu2.load_battery_bytes(&snapshot);
  for i in 0..16u8 {
    assert_eq!(emu2.read(0xA000 + u16::from(i)), 0xA0 + i, "ram[{i:#04X}]");
  }
}

#[test]
fn short_snapshot_zero_pads() {
  let mut emu = Engine::try_new(battery_rom()).expect("valid ROM");
  emu.write(0x0000, 0x0A);
  emu.load_battery_bytes(&[0x11, 0x22]);
  assert_eq!(emu.read(0xA000), 0x11);
  assert_eq!(emu.read(0xA001), 0x22);
  assert_eq!(emu.read(0xA002), 0x00);
}

#[test]
fn no_battery_is_empty_and_ignores_loads() {
  // Mapper None, no RAM, no battery.
  let mut rom = vec![0u8; 32 * 1024];
  rom[0x0147] = 0x00;
  rom[0x0148] = 0x00;
    support::fix_header_checksum(&mut rom);
  let mut emu = Engine::try_new(rom).expect("valid ROM");
  assert_eq!(emu.save_battery_bytes().len(), 0);
  emu.load_battery_bytes(&[0xFF; 16]); // no-op, must not panic
}

#[test]
fn battery_writes_move_on_ram_writes_and_loads_not_reads_or_rom_writes() {
  let mut emu = Engine::try_new(battery_rom()).expect("valid ROM");
  let start = emu.battery_writes();

  // A ROM-window write (the RAM-enable register) and a read leave it alone.
  emu.write(0x0000, 0x0A);
  let _ = emu.read(0xA000);
  assert_eq!(emu.battery_writes(), start);

  emu.write(0xA000, 0x42);
  let after_write = emu.battery_writes();
  assert_ne!(after_write, start, "RAM write did not move the counter");

  emu.load_battery_bytes(&[0x11]);
  assert_ne!(emu.battery_writes(), after_write, "load did not move it");
}
