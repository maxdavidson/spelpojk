//! OAM DMA ($FF46) integration tests: the 160-byte transfer into OAM
//! from bus-readable sources (WRAM, ROM, HRAM), write-only register
//! behavior, and restart-by-rewrite.
mod support;

use spelpojk_core::Engine;

/// 32 KiB zeroed ROM with a valid header (mapper None). Logo area stays
/// zeroed: logo enforcement was removed. It jumps to HRAM at once, as code
/// waiting out a DMA must: on DMG the ROM shares a bus with WRAM, so a CPU
/// running there during a WRAM transfer would fetch the bytes being copied.
fn base_rom() -> Vec<u8> {
  let mut rom = vec![0u8; 32 * 1024];
  rom[0x0100..0x0103].copy_from_slice(&[0xC3, 0x80, 0xFF]); // jp $FF80
  rom[0x0147] = 0x00; // Mapper None
  rom[0x0148] = 0x00; // 2 banks (32 KiB)
  support::fix_header_checksum(&mut rom);
  rom
}

/// An engine for `rom`, its CPU spinning in HRAM.
fn engine(rom: Vec<u8>) -> Engine {
  let mut emu = Engine::new(rom).expect("valid ROM");
  emu.write(0xFF80, 0x18); // jr -2
  emu.write(0xFF81, 0xFE);
  // Run the jump, so the CPU is in HRAM before any transfer starts.
  emu.tick_cycles(16);
  assert!(emu.cpu_regs().pc() >= 0xFF80);
  emu
}

#[test]
fn wram_to_oam() {
  let mut emu = engine(base_rom());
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
  let mut emu = engine(rom);
  emu.write(0xFF46, 0x02);
  // The transfer takes 162 M-cycles (648 T-cycles) to finish.
  emu.tick_cycles(648);
  for i in 0..0xA0u8 {
    let want = i.wrapping_mul(3).wrapping_add(7);
    assert_eq!(emu.read(0xFE00 + u16::from(i)), want, "oam[{i:#04X}]");
  }
}

#[test]
fn page_ff_reads_wram_on_dmg() {
  let mut emu = engine(base_rom());
  // On DMG, sources from $E000 up read WRAM $2000 lower: page $FF copies
  // $DF00-$DF9F, not I/O and HRAM (Mooneye oam_dma/sources-GS).
  for i in 0..0xA0u8 {
    emu.write(0xDF00 + u16::from(i), i ^ 0x5A);
  }
  emu.write(0xFF46, 0xFF);
  // The transfer takes 162 M-cycles (648 T-cycles) to finish.
  emu.tick_cycles(648);
  for i in 0..0xA0u8 {
    assert_eq!(emu.read(0xFE00 + u16::from(i)), i ^ 0x5A, "oam[{i:#04X}]");
  }
}

#[test]
fn dma_register_reads_back_the_last_write_and_restarts() {
  let mut emu = engine(base_rom());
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
