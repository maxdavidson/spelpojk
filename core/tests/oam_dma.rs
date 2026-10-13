//! OAM DMA ($FF46) integration tests: the 160-byte transfer into OAM
//! from bus-readable sources (WRAM, ROM, HRAM), write-only register
//! behavior, and restart-by-rewrite.
mod support;

use spelpojk::Engine;

/// 32 KiB zeroed ROM with a valid header (mapper None). Logo area stays
/// zeroed: logo enforcement was removed.
fn base_rom() -> Vec<u8> {
  let mut rom = vec![0u8; 32 * 1024];
  rom[0x0147] = 0x00; // Mapper None
  rom[0x0148] = 0x00; // 2 banks (32 KiB)
    support::fix_header_checksum(&mut rom);
  rom
}

#[test]
fn wram_to_oam() {
  let mut emu = Engine::new(base_rom());
  for i in 0..0xA0u8 {
    emu.write(0xC000 + u16::from(i), i ^ 0x5A);
  }
  emu.write(0xFF46, 0xC0);
  // The transfer takes 162 M-cycles (648 T-cycles) to finish.
  emu.tick_cycles(648);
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
  let mut emu = Engine::new(rom);
  emu.write(0xFF46, 0x02);
  // The transfer takes 162 M-cycles (648 T-cycles) to finish.
  emu.tick_cycles(648);
  for i in 0..0xA0u8 {
    let want = i.wrapping_mul(3).wrapping_add(7);
    assert_eq!(emu.read(0xFE00 + u16::from(i)), want, "oam[{i:#04X}]");
  }
}

#[test]
fn hram_to_oam_tail() {
  let mut emu = Engine::new(base_rom());
  // DMA page $FF covers $FF00-$FF9F; the HRAM slice is $FF80-$FF9F.
  for i in 0..0x20u8 {
    emu.write(0xFF80 + u16::from(i), 0xE0 + i);
  }
  emu.write(0xFF46, 0xFF);
  // The transfer takes 162 M-cycles (648 T-cycles) to finish.
  emu.tick_cycles(648);
  for i in 0..0x20u8 {
    assert_eq!(emu.read(0xFE80 + u16::from(i)), 0xE0 + i, "oam tail[{i:#04X}]");
  }
}

#[test]
fn dma_register_reads_back_the_last_write_and_restarts() {
  let mut emu = Engine::new(base_rom());
  for i in 0..0xA0u16 {
    emu.write(0xC000 + i, 0x11);
    emu.write(0xC100 + i, 0x22);
  }
  emu.write(0xFF46, 0xC0);
  // The transfer takes 162 M-cycles (648 T-cycles) to finish.
  emu.tick_cycles(648);
  assert_eq!(emu.read(0xFE00), 0x11);
  // The register reads back the page last written (Mooneye oam_dma/reg_read).
  assert_eq!(emu.read(0xFF46), 0xC0);
  // A second write restarts the transfer from the new page.
  emu.write(0xFF46, 0xC1);
  // The transfer takes 162 M-cycles (648 T-cycles) to finish.
  emu.tick_cycles(648);
  assert_eq!(emu.read(0xFE00), 0x22);
  assert_eq!(emu.read(0xFF46), 0xC1);
}
