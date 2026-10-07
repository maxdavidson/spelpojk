//! OAM DMA ($FF46) integration tests: the 160-byte transfer into OAM
//! from bus-readable sources (WRAM, ROM, HRAM), write-only register
//! behavior, and restart-by-rewrite.

use spelpojk::Emulator;

/// 32 KiB zeroed ROM with a valid header (mapper None). Logo area stays
/// zeroed: logo enforcement was removed.
fn base_rom() -> Vec<u8> {
  let mut rom = vec![0u8; 32 * 1024];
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
fn wram_to_oam() {
  let mut emu = Emulator::new(base_rom());
  for i in 0..0xA0u8 {
    emu.write(0xC000 + u16::from(i), i ^ 0x5A);
  }
  emu.write(0xFF46, 0xC0);
  for i in 0..0xA0u8 {
    assert_eq!(emu.read(0xFE00 + u16::from(i)), i ^ 0x5A, "oam[{i:#04X}]");
  }
}

#[test]
fn rom_to_oam() {
  let mut rom = base_rom();
  for i in 0..0xA0u8 {
    rom[0x0200 + usize::from(i)] = i.wrapping_mul(3).wrapping_add(7);
  }
  let mut emu = Emulator::new(rom);
  emu.write(0xFF46, 0x02);
  for i in 0..0xA0u8 {
    let want = i.wrapping_mul(3).wrapping_add(7);
    assert_eq!(emu.read(0xFE00 + u16::from(i)), want, "oam[{i:#04X}]");
  }
}

#[test]
fn hram_to_oam_tail() {
  let mut emu = Emulator::new(base_rom());
  // DMA page $FF covers $FF00-$FF9F; the HRAM slice is $FF80-$FF9F.
  for i in 0..0x20u8 {
    emu.write(0xFF80 + u16::from(i), 0xE0 + i);
  }
  emu.write(0xFF46, 0xFF);
  for i in 0..0x20u8 {
    assert_eq!(emu.read(0xFE80 + u16::from(i)), 0xE0 + i, "oam tail[{i:#04X}]");
  }
}

#[test]
fn dma_register_reads_ff_and_restarts() {
  let mut emu = Emulator::new(base_rom());
  for i in 0..0xA0u16 {
    emu.write(0xC000 + i, 0x11);
    emu.write(0xC100 + i, 0x22);
  }
  emu.write(0xFF46, 0xC0);
  assert_eq!(emu.read(0xFE00), 0x11);
  // $FF46 is write-only.
  assert_eq!(emu.read(0xFF46), 0xFF);
  // A second write restarts the transfer from the new page.
  emu.write(0xFF46, 0xC1);
  assert_eq!(emu.read(0xFE00), 0x22);
  assert_eq!(emu.read(0xFF46), 0xFF);
}
