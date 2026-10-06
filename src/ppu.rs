use crate::mem::Memory;

/// One scanline in T-cycles (master clocks at 4.194304 MHz).
const CYCLES_PER_SCANLINE: u32 = 456;

/// Total lines per frame: 144 visible + 10 VBL.
const LINES_PER_FRAME: u8 = 154;

/// DMG shades as BGR555 (white/light/dark/black). The framebuffer always
/// holds BGR555, even in DMG mode, so CGB color later needs no rework.
const DMG_GRAY: [u16; 4] = [0x7FFF, 0x56B5, 0x294A, 0x0000];

/// Display framebuffer: one BGR555 pixel per screen dot, row-major.
/// Written progressively, one scanline at a time, so mid-frame register
/// changes only affect later lines (as on hardware).
pub struct Framebuffer {
  pub pixels: [u16; Framebuffer::WIDTH * Framebuffer::HEIGHT],
}

impl Framebuffer {
  pub const WIDTH: usize = 160;
  pub const HEIGHT: usize = 144;

  pub fn new() -> Self {
    Self { pixels: [0u16; Framebuffer::WIDTH * Framebuffer::HEIGHT] }
  }
}

pub struct PPU {
  /// Current line within the frame (0-153).
  line: u8,

  /// Window internal line counter: advances on lines where the window
  /// could render (LY >= WY), independently of WX.
  win_line: u8,

  /// T-cycles accumulated toward the next line.
  scanline_cycles: u32,

  /// Display framebuffer.
  framebuffer: Framebuffer,
}

impl PPU {
  pub fn new() -> Self {
    Self {
      line: 0,
      scanline_cycles: 0,
      framebuffer: Framebuffer::new(),
      win_line: 0,
    }
  }

  pub fn framebuffer(&self) -> &Framebuffer {
    &self.framebuffer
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
      // A completed visible line is rendered as it ends: background,
      // then the window over it.
      if (1..=144).contains(&self.line) {
        let ly = self.line - 1;
        self.render_background_line(ly, mem);
        // WY is readable here; WX is read per-pixel below via mem.
        if mem.io[0x4A] <= ly {
          self.render_window_line(ly, mem);
          self.win_line = self.win_line.wrapping_add(1);
        }
      }
      if self.line == 0 {
        self.win_line = 0;
      }
    }

    let ly = self.line;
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

  /// Shade (0-3) of one background/window pixel: tile fetch, bit
  /// planes, and BGP applied. Coordinates must already be wrapped so tile
  /// indices stay inside the 32x32 map.
  fn map_pixel(
    map_base: usize,
    tile_col: usize,
    tile_row: usize,
    pixel_bit: usize,
    pixel_row: usize,
    lcdc: u8,
    bgp: u8,
    mem: &Memory,
  ) -> u8 {
    debug_assert!(tile_col < 32 && tile_row < 32);
    let tile = mem.vram[map_base + tile_row * 32 + tile_col];
    // Tile data: unsigned $8000-bank, or signed $9000-bank.
    let tile_off = if lcdc & 0x10 != 0 {
      usize::from(tile) * 16
    } else if tile < 0x80 {
      0x1000 + usize::from(tile) * 16
    } else {
      0x1000 - (0x100 - usize::from(tile)) * 16
    };
    let b0 = mem.vram[tile_off + pixel_row * 2];
    let b1 = mem.vram[tile_off + pixel_row * 2 + 1];
    let color = ((b1 >> pixel_bit) & 1) << 1 | ((b0 >> pixel_bit) & 1);
    (bgp >> (color * 2)) & 0x03
  }

  /// Render one background scanline into the framebuffer.
  ///
  /// `ly` is the 0-143 line that just completed. LCDC off leaves previous
  /// contents (timing keeps free-running, as before).
  fn render_background_line(&mut self, ly: u8, mem: &Memory) {
    let lcdc = mem.io[0x40];
    if lcdc & 0x80 == 0 {
      return;
    }
    let scy = usize::from(mem.io[0x42]);
    let scx = usize::from(mem.io[0x43]);
    let bgp = mem.io[0x47];
    let map_base: usize = if lcdc & 0x08 != 0 { 0x1C00 } else { 0x1800 };
    let y = (usize::from(ly) + scy) % 256;
    for x in 0..Framebuffer::WIDTH {
      let shade = if lcdc & 0x01 == 0 {
        // Background disabled: blank (white).
        0
      } else {
        let sx = (x + scx) % 256;
        Self::map_pixel(
          map_base,
          sx / 8,
          y / 8,
          7 - sx % 8,
          y % 8,
          lcdc,
          bgp,
          mem,
        )
      };
      self.framebuffer.pixels[usize::from(ly) * Framebuffer::WIDTH + x] =
        DMG_GRAY[usize::from(shade)];
    }
  }

  /// Render the window over the already-drawn background, if enabled and
  /// covering this line. Uses its own line counter (`win_line`).
  fn render_window_line(&mut self, ly: u8, mem: &Memory) {
    let lcdc = mem.io[0x40];
    if lcdc & 0x80 == 0 || lcdc & 0x20 == 0 {
      return;
    }
    let wx = mem.io[0x4B];
    // Window pixels appear at screen x >= WX-7.
    let start_x = usize::from(wx.saturating_sub(7));
    if start_x >= Framebuffer::WIDTH {
      return;
    }
    let bgp = mem.io[0x47];
    let map_base: usize = if lcdc & 0x40 != 0 { 0x1C00 } else { 0x1800 };
    let tile_row = usize::from(self.win_line) / 8;
    let pixel_row = usize::from(self.win_line) % 8;
    for x in start_x..Framebuffer::WIDTH {
      // Window-internal column (0 at the window's left edge, which may
      // sit left of the screen when WX < 7).
      let wx_px = x + 7 - usize::from(wx);
      let shade = Self::map_pixel(
        map_base,
        wx_px / 8,
        tile_row,
        7 - wx_px % 8,
        pixel_row,
        lcdc,
        bgp,
        mem,
      );
      self.framebuffer.pixels[usize::from(ly) * Framebuffer::WIDTH + x] =
        DMG_GRAY[usize::from(shade)];
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  /// VRAM preloaded with tile 0 = all color 0 and tile 1 = checkerboard,
  /// map filled with tile 1 except the top-left tile 0.
  fn checker_mem() -> Memory {
    let mut mem = Memory::new();
    for row in 0..8u8 {
      let bits = if row % 2 == 0 { 0xAA } else { 0x55 };
      mem.vram[16 + usize::from(row) * 2] = bits;
      mem.vram[16 + usize::from(row) * 2 + 1] = bits;
    }
    for i in 0..32 * 32 {
      mem.vram[0x1800 + i] = 1;
    }
    mem.vram[0x1800] = 0;
    mem.io[0x40] = 0x91; // LCD on, unsigned tiles, map $9800, BG on
    mem.io[0x47] = 0xE4; // identity palette
    mem
  }

  fn run_lines(ppu: &mut PPU, mem: &mut Memory, lines: u32) {
    for _ in 0..lines {
      ppu.tick(CYCLES_PER_SCANLINE, mem);
    }
  }

  #[test]
  fn solid_tile_renders_white() {
    let mut ppu = PPU::new();
    let mut mem = Memory::new();
    mem.io[0x40] = 0x91;
    mem.io[0x47] = 0xE4;
    run_lines(&mut ppu, &mut mem, 10);
    assert!(ppu.framebuffer.pixels[..10 * 160].iter().all(|&p| p == 0x7FFF));
  }

  #[test]
  fn checker_pattern_and_palette() {
    let mut ppu = PPU::new();
    let mut mem = checker_mem();
    run_lines(&mut ppu, &mut mem, 8);
    // Top-left 8x8 tile is solid 0 -> white; its right neighbor starts
    // with pixel (7,0),(0,1)... = color 3 -> black under identity BGP.
    // Tile row 1 starts at framebuffer row 8.
    assert_eq!(ppu.framebuffer.pixels[0], 0x7FFF);
    assert_eq!(ppu.framebuffer.pixels[8], 0x0000);
    assert_eq!(ppu.framebuffer.pixels[8 * 160], 0x0000);
    // Inverted palette flips them.
    mem.io[0x47] = 0x1B;
    run_lines(&mut ppu, &mut mem, 154);
    assert_eq!(ppu.framebuffer.pixels[8], 0x7FFF);
  }

  #[test]
  fn window_covers_background() {
    let mut ppu = PPU::new();
    let mut mem = checker_mem();
    // Window map $9C00 filled with tile 1 over a white background map.
    for i in 0..32 * 32 {
      mem.vram[0x1C00 + i] = 1;
    }
    mem.io[0x40] = 0xF1; // LCD on, window map $9C00, window on, BG on
    mem.io[0x4A] = 0; // WY = 0
    mem.io[0x4B] = 7; // WX = 7: window starts at screen x = 0
    run_lines(&mut ppu, &mut mem, 8);
    // Window column 0, row 0: checker tile starts black.
    assert_eq!(ppu.framebuffer.pixels[0], 0x0000);
    // WX = 0 shifts the window 7px left: pixel 0 shows window column 7
    // (row 0 of 0xAA is 1,0,1,0... from bit 7, so column 7 reads 0).
    mem.io[0x4B] = 0;
    run_lines(&mut ppu, &mut mem, 154 + 8);
    assert_eq!(ppu.framebuffer.pixels[8 * 160], 0x7FFF);
  }
  #[test]
  fn scroll_shifts_pattern() {
    let mut ppu = PPU::new();
    let mut mem = checker_mem();
    mem.io[0x43] = 4; // SCX = 4
    run_lines(&mut ppu, &mut mem, 8);
    // Pixel 0 now shows what pixel 4 showed: row 0 is 1,0,1,0... from
    // tile 1, so pixel 4 (was color 3) moves to pixel 0... but tile 0
    // still covers pixels 0-3 shifted: tile 0 spans sx 252-255,0-3.
    // sx=252..255 are tile 0 (white), sx=0..3 of next... check black at 4.
    assert_eq!(ppu.framebuffer.pixels[0], 0x7FFF);
    assert_eq!(ppu.framebuffer.pixels[4], 0x0000);
  }
}
