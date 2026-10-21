//! HDMA ($FF51-$FF55) integration tests: GDMA (synchronous copy) and `HBlank`
//! DMA (one block paced into each visible-line `HBlank`), plus register
//! masking, length encoding, readback, and the running-bit lifecycle.
mod support;

use spelpojk_core::{Engine, SystemMode};

/// 32 KiB zeroed CGB ROM (mapper None, CGB flag set). The CPU idles on a
/// stream of NOPs from 0x0100 — harmless, and it drives the PPU so paced
/// `HBlank` transfers can be observed.
fn cgb_rom() -> Vec<u8> {
  let mut rom = vec![0u8; 32 * 1024];
  rom[0x0143] = 0x80; // CGB + DMG compatible
  rom[0x0147] = 0x00; // Mapper None
  rom[0x0148] = 0x00; // 2 banks (32 KiB)
  support::fix_header_checksum(&mut rom);
  rom
}

/// Force CGB mode regardless of the header flag.
fn cgb() -> Engine {
  Engine::new_in_mode(cgb_rom(), SystemMode::Cgb).expect("valid CGB ROM")
}

/// Write `len` bytes starting at `addr`, byte `i` = `base + i`.
fn fill(emu: &mut Engine, addr: u16, len: usize, base: u8) {
  for i in 0..len {
    let offset = u16::try_from(i).expect("fill length fits u16");
    let byte = u8::try_from(i).expect("fill length fits u8");
    emu.write(addr + offset, base.wrapping_add(byte));
  }
}

/// Assert VRAM from `addr` is `base + i` for `len` bytes.
fn assert_vram(emu: &mut Engine, addr: u16, len: usize, base: u8) {
  for i in 0..len {
    let offset = u16::try_from(i).expect("fill length fits u16");
    let byte = u8::try_from(i).expect("fill length fits u8");
    assert_eq!(emu.read(addr + offset), base.wrapping_add(byte));
  }
}

fn set_src(emu: &mut Engine, src: u16) {
  emu.write(0xFF51, (src >> 8) as u8);
  emu.write(0xFF52, (src & 0xFF) as u8);
}

fn set_dst(emu: &mut Engine, dst: u16) {
  emu.write(0xFF53, (dst >> 8) as u8);
  emu.write(0xFF54, (dst & 0xFF) as u8);
}

/// GDMA ($FF55 bit 7 = 0) copies every block at once, CPU halted until
/// done; this model runs the copy synchronously on the write.
#[test]
fn gdma_copies_wram_to_vram_and_clears_running_bit() {
  let mut emu = cgb();
  fill(&mut emu, 0xC000, 32, 0xC0);
  set_src(&mut emu, 0xC000);
  set_dst(&mut emu, 0x8000);
  // Value 1 -> (1 + 1) blocks = 32 bytes, GDMA.
  emu.write(0xFF55, 1);
  assert_vram(&mut emu, 0x8000, 32, 0xC0);
  // GDMA is synchronous: running bit cleared, FF55 reads back $FF.
  assert_eq!(emu.read(0xFF55), 0xFF);
}

/// The source base comes from $FF51/$FF52, so a different source slice is
/// copied when the registers point elsewhere.
#[test]
fn gdma_source_register_determines_source() {
  let mut emu = cgb();
  fill(&mut emu, 0xC000, 32, 0x40);
  fill(&mut emu, 0xC100, 32, 0x60);
  set_src(&mut emu, 0xC100);
  set_dst(&mut emu, 0x8000);
  emu.write(0xFF55, 1); // 2 blocks
  assert_vram(&mut emu, 0x8000, 32, 0x60);
}

/// Transfer length is `(value & 0x7F) + 1` sixteen-byte blocks.
#[test]
fn gdma_length_encoding_is_blocks_minus_one() {
  let mut emu = cgb();
  fill(&mut emu, 0xC000, 64, 0xA0);
  set_src(&mut emu, 0xC000);
  set_dst(&mut emu, 0x8000);
  // Value 3 -> (3 + 1) blocks = 64 bytes.
  emu.write(0xFF55, 3);
  assert_vram(&mut emu, 0x8000, 64, 0xA0);
  // The byte just past the transfer is untouched.
  assert_eq!(emu.read(0x8040), 0);
}

/// GDMA reads the source through the bus, so a ROM source works.
#[test]
fn gdma_reads_from_rom() {
  let mut rom = cgb_rom();
  for i in 0..32u8 {
    rom[0x0200 + usize::from(i)] = 0x30u8.wrapping_add(i);
  }
  let mut emu =
    Engine::new_in_mode(rom, SystemMode::Cgb).expect("valid CGB ROM");
  set_src(&mut emu, 0x0200);
  set_dst(&mut emu, 0x8000);
  emu.write(0xFF55, 1); // 2 blocks
  assert_vram(&mut emu, 0x8000, 32, 0x30);
}

/// Destination lower four bits are ignored and the address is forced into
/// the VRAM window.
#[test]
fn gdma_destination_low_bits_are_cleared() {
  let mut emu = cgb();
  fill(&mut emu, 0xC000, 16, 0x90);
  set_src(&mut emu, 0xC000);
  // $800B: low four bits ignored -> $8000.
  set_dst(&mut emu, 0x800B);
  emu.write(0xFF55, 0); // 1 block = 16 bytes
  assert_vram(&mut emu, 0x8000, 16, 0x90);
}

/// On DMG the HDMA registers are unmapped: writes are a no-op and reads
/// return $FF.
#[test]
fn dmg_ignores_hdma_registers() {
  let mut emu =
    Engine::new_in_mode(cgb_rom(), SystemMode::Dmg).expect("valid ROM");
  emu.write(0xFF51, 0xC0);
  emu.write(0xFF52, 0x00);
  emu.write(0xFF53, 0x80);
  emu.write(0xFF54, 0x00);
  emu.write(0xFF55, 1); // would be GDMA on CGB
  // VRAM untouched (still zeroed).
  assert_eq!(emu.read(0x8000), 0);
  // The registers are unmapped: reads return $FF.
  assert_eq!(emu.read(0xFF51), 0xFF);
  assert_eq!(emu.read(0xFF52), 0xFF);
  assert_eq!(emu.read(0xFF53), 0xFF);
  assert_eq!(emu.read(0xFF54), 0xFF);
  assert_eq!(emu.read(0xFF55), 0xFF);
}

/// Starting a paced `HBlank` transfer reports it active (running bit clear)
/// with the remaining block count in the readback.
#[test]
fn hblank_start_reports_active_and_remaining() {
  let mut emu = cgb();
  set_src(&mut emu, 0xC000);
  set_dst(&mut emu, 0x8000);
  // 8 blocks (value 7), HBlank DMA (bit 7 = 1).
  emu.write(0xFF55, 0x87);
  // Running bit (FF55 bit 7) is clear while active; lower 7 report
  // remaining blocks minus one: (8 - 1) = 7.
  assert_eq!(emu.read(0xFF55), 0x07);
  assert_eq!(emu.read(0xFF55) & 0x80, 0, "running bit should be clear");
}

/// `HBlank` DMA transfers one block per visible-line `HBlank` period, then the
/// running bit clears once the transfer is exhausted.
#[test]
fn hblank_transfers_one_block_per_hblank_then_completes() {
  let mut emu = cgb();
  fill(&mut emu, 0xC000, 128, 0x50);
  set_src(&mut emu, 0xC000);
  set_dst(&mut emu, 0x8000);
  // 8 blocks (value 7), HBlank DMA.
  emu.write(0xFF55, 0x87);

  // One block drains per visible-line HBlank period. Line 0's HBlank begins
  // at dot 252 (T-cycle 252); line 1's at T-cycle 708. A tick of ~400
  // clocks reaches line 0's HBlank but not line 1's, so exactly one block
  // has transferred.
  emu.tick_cycles(400);
  assert_vram(&mut emu, 0x8000, 16, 0x50);
  assert_eq!(emu.read(0x8010), 0, "block 1 not yet transferred");
  // Readback reports the seven blocks still outstanding (8 - 1 drained).
  assert_eq!(emu.read(0xFF55), 0x06);

  // The rest drain over the following HBlanks; one full frame covers far
  // more than eight lines, so all eight blocks complete and the running
  // bit clears.
  emu.tick_cycles(70224);
  assert_vram(&mut emu, 0x8000, 128, 0x50);
  assert_eq!(emu.read(0xFF55), 0xFF);
}

/// Clearing bit 7 of $FF55 on a running `HBlank` transfer terminates it: the
/// readback keeps the remaining count but reports "not active".
#[test]
fn hblank_manual_termination_reports_inactive_with_remaining() {
  let mut emu = cgb();
  set_src(&mut emu, 0xC000);
  set_dst(&mut emu, 0x8000);
  emu.write(0xFF55, 0x87); // start HBlank, 8 blocks
  assert_eq!(emu.read(0xFF55), 0x07); // active, 8 blocks
  // Clearing bit 7 terminates the running transfer (Pan Docs).
  emu.write(0xFF55, 0x00);
  // Readback keeps the remaining count (8 -> 7) but sets the "not active"
  // bit: 0x80 | 7 = 0x87.
  assert_eq!(emu.read(0xFF55), 0x87);
}

#[test]
fn gdma_moves_the_source_and_destination_on() {
  let mut emu = cgb();
  fill(&mut emu, 0xC000, 0x40, 0x10);
  emu.write(0xFF51, 0xC0);
  emu.write(0xFF52, 0x00);
  emu.write(0xFF53, 0x80);
  emu.write(0xFF54, 0x00);
  // Two blocks, copied from $C000 to $8000.
  emu.write(0xFF55, 0x01);
  // The next transfer names only its length. It must carry on from where the
  // first stopped: $C020 to $8020.
  emu.write(0xFF55, 0x00);
  assert_vram(&mut emu, 0x8000, 0x20, 0x10);
  assert_vram(&mut emu, 0x8020, 0x10, 0x30);
}
