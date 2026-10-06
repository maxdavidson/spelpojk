use crate::mem::Memory;

/// One scanline in T-cycles (master clocks at 4.194304 MHz).
const CYCLES_PER_SCANLINE: u32 = 456;

/// Total lines per frame: 144 visible + 10 VBL.
const LINES_PER_FRAME: u32 = 154;

pub struct PPU {
  /// Current line within the frame (0-153).
  line: u32,

  /// T-cycles accumulated toward the next line.
  scanline_cycles: u32,
}

impl PPU {
  pub fn new() -> Self {
    Self { line: 0, scanline_cycles: 0 }
  }

  pub fn tick(&mut self, cycles_t: u32, mem: &mut Memory) {
    self.scanline_cycles += cycles_t;
    while self.scanline_cycles >= CYCLES_PER_SCANLINE {
      self.scanline_cycles -= CYCLES_PER_SCANLINE;
      self.line += 1;
      if self.line >= LINES_PER_FRAME {
        self.line = 0;
      }
      // IF (0xFF0F): VBLANK interrupt request on entry to VBL (bit 0).
      if self.line == 144 {
        mem.write(0xFF0F, mem.read(0xFF0F) | 0x01);
      }
    }

    let ly = self.line as u8;
    let in_vbl = self.line >= 144;

    // Publish LY (0xFF44) so the ROM can poll it for VBL sync.
    mem.write(0xFF44, ly);

    // STAT (0xFF41): hardware-managed bits (ROM owns bits 3-7):
    //   bit 0 = line flag (visible lines)
    //   bit 1 = VBLANK flag (lines 144-153)
    //   bit 2 = LYC flag (LY == LYC, 0xFF45)
    let lyc = mem.read(0xFF45);
    let mut stat = mem.read(0xFF41) & 0b1110_0000;
    if self.line >= 1 && self.line <= 143 {
      stat |= 0x01;
    }
    if in_vbl {
      stat |= 0x02;
    }
    if ly == lyc {
      stat |= 0x04;
    }
    mem.write(0xFF41, stat);
  }
}
