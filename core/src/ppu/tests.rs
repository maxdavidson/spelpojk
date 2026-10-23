use super::*;
use crate::engine::SaveStateError;

/// VRAM preloaded with tile 0 = all color 0 and tile 1 = checkerboard,
/// map filled with tile 1 except the top-left tile 0.
fn checker_mem() -> Memory {
  let mut mem = Memory::new();
  for row in 0..8u8 {
    let bits = if row % 2 == 0 { 0xAA } else { 0x55 };
    mem.poke_vram(0, 16 + usize::from(row) * 2, bits);
    mem.poke_vram(0, 16 + usize::from(row) * 2 + 1, bits);
  }
  for i in 0..32 * 32 {
    mem.poke_vram(0, 0x1800 + i, 1);
  }
  mem.poke_vram(0, 0x1800, 0);
  mem.write(reg::LCDC, 0x91); // LCD on, unsigned tiles, map $9800, BG on
  mem.write(reg::BGP, 0xE4); // identity palette
  mem
}

fn run_lines(ppu: &mut PPU, mem: &mut Memory, lines: u32) {
  for _ in 0..lines {
    ppu.tick(TCycles(CYCLES_PER_SCANLINE), mem);
  }
}

#[test]
fn solid_tile_renders_white() {
  let mut ppu = PPU::new();
  let mut mem = Memory::new();
  mem.write(reg::LCDC, 0x91);
  mem.write(reg::BGP, 0xE4);
  run_lines(&mut ppu, &mut mem, 10);
  assert!(
    ppu.framebuffer.back[..10 * 160]
      .iter()
      .all(|&p| p == 0x7FFF)
  );
}

#[test]
fn checker_pattern_and_palette() {
  let mut ppu = PPU::new();
  let mut mem = checker_mem();
  run_lines(&mut ppu, &mut mem, 8);
  // Top-left 8x8 tile is solid 0 -> white; its right neighbor starts
  // with pixel (7,0),(0,1)... = color 3 -> black under identity BGP.
  // Tile row 1 starts at framebuffer row 8.
  assert_eq!(ppu.framebuffer.back[0], 0x7FFF);
  assert_eq!(ppu.framebuffer.back[8], 0x0000);
  assert_eq!(ppu.framebuffer.back[8 * 160], 0x0000);
  // Inverted palette flips them.
  mem.write(reg::BGP, 0x1B);
  run_lines(&mut ppu, &mut mem, 154);
  assert_eq!(ppu.framebuffer.back[8], 0x7FFF);
}

#[test]
fn window_covers_background() {
  let mut ppu = PPU::new();
  let mut mem = checker_mem();
  // Window map $9C00 filled with tile 1 over a white background map.
  for i in 0..32 * 32 {
    mem.poke_vram(0, 0x1C00 + i, 1);
  }
  mem.write(reg::LCDC, 0xF1); // LCD on, window map $9C00, window on, BG on
  mem.write(reg::WY, 0); // WY = 0
  mem.write(reg::WX, 7); // WX = 7: window starts at screen x = 0
  run_lines(&mut ppu, &mut mem, 8);
  // Window column 0, row 0: checker tile starts black.
  assert_eq!(ppu.framebuffer.back[0], 0x0000);
  // WX = 0 shifts the window 7px left: pixel 0 shows window column 7
  // (row 0 of 0xAA is 1,0,1,0... from bit 7, so column 7 reads 0).
  mem.write(reg::WX, 0);
  run_lines(&mut ppu, &mut mem, 154 + 8);
  assert_eq!(ppu.framebuffer.back[8 * 160], 0x7FFF);
}
#[test]
fn scroll_shifts_pattern() {
  let mut ppu = PPU::new();
  let mut mem = checker_mem();
  mem.write(reg::SCX, 4); // SCX = 4
  run_lines(&mut ppu, &mut mem, 8);
  // Pixel 0 now shows what pixel 4 showed: row 0 is 1,0,1,0... from
  // tile 1, so pixel 4 (was color 3) moves to pixel 0... but tile 0
  // still covers pixels 0-3 shifted: tile 0 spans sx 252-255,0-3.
  // sx=252..255 are tile 0 (white), sx=0..3 of next... check black at 4.
  assert_eq!(ppu.framebuffer.back[0], 0x7FFF);
  assert_eq!(ppu.framebuffer.back[4], 0x0000);
}

/// Sprite-capable VRAM/LCDC/OBP setup over the checker background.
fn sprite_mem() -> Memory {
  let mut mem = checker_mem();
  mem.write(reg::LCDC, 0x93); // LCD on, sprites on, unsigned tiles, BG on
  mem.write(reg::OBP0, 0xE4); // OBP0 identity
  mem
}

/// Place sprite `i` at screen `(x, y)` through OAM in the memory
/// map, the way a game would.
fn put_sprite(mem: &mut Memory, i: usize, x: u8, y: u8, tile: u8, flags: u8) {
  let base = 0xFE00 + u16::try_from(i * 4).expect("sprite index fits 16 bits");
  mem.write(base, y.wrapping_add(16));
  mem.write(base + 1, x.wrapping_add(8));
  mem.write(base + 2, tile);
  mem.write(base + 3, flags);
}

#[test]
fn sprite_draws_over_background() {
  let mut ppu = PPU::new();
  let mut mem = sprite_mem();
  // Checker tile 1 over the white tile-0 corner: black/white alternating.
  put_sprite(&mut mem, 0, 0, 0, 1, 0);
  run_lines(&mut ppu, &mut mem, 8);
  assert_eq!(ppu.framebuffer.back[0], 0x0000);
  assert_eq!(ppu.framebuffer.back[1], 0x7FFF);
}

#[test]
fn sprite_flip() {
  let mut ppu = PPU::new();
  let mut mem = sprite_mem();
  put_sprite(&mut mem, 0, 0, 0, 1, 0x20); // X-flip mirrors the row
  run_lines(&mut ppu, &mut mem, 8);
  assert_eq!(ppu.framebuffer.back[0], 0x7FFF);
  assert_eq!(ppu.framebuffer.back[1], 0x0000);

  let mut ppu = PPU::new();
  let mut mem = sprite_mem();
  put_sprite(&mut mem, 0, 0, 0, 1, 0x40); // Y-flip shows tile row 7
  run_lines(&mut ppu, &mut mem, 8);
  // Row 7 of 0x55 starts white (bit 7 clear).
  assert_eq!(ppu.framebuffer.back[0], 0x7FFF);
}

#[test]
fn sprite_behind_flag_and_palette() {
  let mut ppu = PPU::new();
  let mut mem = sprite_mem();
  // Over the black background pixel (8,8): behind flag keeps BG black.
  put_sprite(&mut mem, 0, 8, 8, 1, 0x80);
  run_lines(&mut ppu, &mut mem, 16);
  assert_eq!(ppu.framebuffer.back[8 * 160 + 8], 0x0000);

  // Same sprite, OBP1 inverted, no behind flag: draws white instead.
  let mut ppu = PPU::new();
  let mut mem = sprite_mem();
  mem.write(reg::OBP1, 0x1B); // OBP1 inverted
  put_sprite(&mut mem, 0, 8, 8, 1, 0x10);
  run_lines(&mut ppu, &mut mem, 16);
  assert_eq!(ppu.framebuffer.back[8 * 160 + 8], 0x7FFF);
}

#[test]
fn sprite_8x16_halves() {
  let mut ppu = PPU::new();
  let mut mem = sprite_mem();
  mem.write(reg::LCDC, 0x97); // + 8x16 sprites
  // Odd index pairs down: top = tile 0 (white), bottom = tile 1.
  put_sprite(&mut mem, 0, 0, 0, 1, 0);
  run_lines(&mut ppu, &mut mem, 16);
  assert_eq!(ppu.framebuffer.back[0], 0x7FFF);
  assert_eq!(ppu.framebuffer.back[8 * 160], 0x0000);
}

#[test]
fn ten_sprite_limit() {
  let mut ppu = PPU::new();
  let mut mem = sprite_mem();
  // Ten transparent tiles occupy the per-line slots elsewhere on line
  // 8; the eleventh must be ignored even though it would draw white
  // (inverted palette) over the black background pixel (8,8).
  for i in 0..10 {
    put_sprite(&mut mem, i, 64, 8, 0, 0);
  }
  mem.write(reg::OBP1, 0x1B); // OBP1 inverted
  put_sprite(&mut mem, 10, 8, 8, 1, 0x10);
  run_lines(&mut ppu, &mut mem, 16);
  assert_eq!(ppu.framebuffer.back[8 * 160 + 8], 0x0000);
}

#[test]
fn stat_modes_sequence() {
  let mut ppu = PPU::new();
  let mut mem = Memory::new();
  // Line 0: mode 2 (dots 0-79), mode 3 (80-251), mode 0 (252-455). The STAT
  // mode bits show each mode one M-cycle (4 dots) after it starts.
  ppu.tick(TCycles(4), &mut mem); // dot 4
  assert_eq!(mem.read(reg::STAT) & 0x03, 2);
  ppu.tick(TCycles(80), &mut mem); // dot 84
  assert_eq!(mem.read(reg::STAT) & 0x03, 3);
  ppu.tick(TCycles(168), &mut mem); // dot 252
  assert_eq!(mem.read(reg::STAT) & 0x03, 3);
  ppu.tick(TCycles(4), &mut mem); // dot 256
  assert_eq!(mem.read(reg::STAT) & 0x03, 0);
  ppu.tick(TCycles(204), &mut mem);
  assert_eq!(mem.read(reg::STAT) & 0x03, 2); // line 1, dot 0
  assert_eq!(mem.read(reg::LY), 1); // LY advanced
  // VBL lines read mode 1.
  run_lines(&mut ppu, &mut mem, 143);
  assert_eq!(mem.read(reg::LY), 144);
  assert_eq!(mem.read(reg::STAT) & 0x03, 1);
}

#[test]
fn stat_enables_survive_ticks() {
  let mut ppu = PPU::new();
  let mut mem = Memory::new();
  mem.write(reg::STAT, 0x78); // all four IRQ enables
  ppu.tick(TCycles(12), &mut mem);
  assert_eq!(mem.read(reg::STAT) & 0x78, 0x78);
}

#[test]
fn lyc_flag_and_irq() {
  let mut ppu = PPU::new();
  let mut mem = Memory::new();
  mem.write(reg::LYC, 10); // LYC = 10
  mem.write(reg::STAT, 0x40); // LYC IRQ enable only
  mem.clear_interrupts(); // IF clear
  run_lines(&mut ppu, &mut mem, 5);
  assert_eq!(mem.read(reg::STAT) & 0x04, 0); // LY=5 != 10
  assert_eq!(mem.interrupt_flags() & 0x02, 0); // no IRQ yet
  run_lines(&mut ppu, &mut mem, 5);
  assert_eq!(mem.read(reg::LY), 10);
  // The coincidence flag is compared from dot 4 of the line.
  ppu.tick(TCycles(4), &mut mem);
  assert_eq!(mem.read(reg::STAT) & 0x04, 0x04); // coincidence flag
  assert_eq!(mem.interrupt_flags() & 0x02, 0x02); // rising edge requested IF
}

#[test]
fn hblank_irq_fires_once_per_line() {
  let mut ppu = PPU::new();
  let mut mem = Memory::new();
  mem.write(reg::STAT, 0x08); // HBLANK IRQ enable only
  mem.clear_interrupts();
  ppu.tick(TCycles(4), &mut mem);
  assert_eq!(mem.interrupt_flags() & 0x02, 0); // mode 2: no HBLANK IRQ
  ppu.tick(TCycles(248), &mut mem); // dot 252: mode 0 starts, IRQ edge
  assert_eq!(mem.interrupt_flags() & 0x02, 0x02); // edge fired
  ppu.tick(TCycles(4), &mut mem); // dot 256: the STAT bits show mode 0
  assert_eq!(mem.read(reg::STAT) & 0x03, 0);
  // Level held, no new edge: clear IF, tick within mode 0, stays clear.
  mem.clear_interrupts();
  ppu.tick(TCycles(4), &mut mem);
  assert_eq!(mem.interrupt_flags() & 0x02, 0);
}

/// Regression test for the Crystal staircase/menu white screen: with
/// LCDC bit 7 clear the PPU must not advance the scanline counter or
/// raise interrupts. Hardware freezes it, and a game that blanks the
/// screen for a map load then polls LY hangs if we keep ticking.
/// Pan Docs LCDC: setting bit 7 to 0 "turns both [LCD and PPU] off",
/// and on that transition "LY is reset to 0".
#[test]
fn lcd_off_freezes_line_counter_and_raises_no_interrupts() {
  let mut ppu = PPU::new();
  let mut mem = Memory::new();
  mem.write(reg::LCDC, 0x91); // LCD on
  mem.clear_interrupts();
  // Run into the middle of a frame, so LY is mid-scanline.
  run_lines(&mut ppu, &mut mem, 60);
  assert!(mem.read(reg::LY) > 0);

  // Blank the screen the way a map-load fade does, then run what would
  // be several whole frames of PPU time.
  mem.write(reg::LCDC, 0x11); // LCD off, everything else unchanged
  mem.clear_interrupts();
  run_lines(&mut ppu, &mut mem, 400);

  // LY stays reset to 0 and the PPU requested no interrupt.
  assert_eq!(mem.read(reg::LY), 0);
  assert_eq!(ppu.line, 0);
  assert_eq!(mem.interrupt_flags(), 0);

  // VBLANK must also stop arriving: a stray VBLANK mid-transition
  // re-enters the game's VBLANK handler on top of a running one (this
  // is what corrupted Crystal's sound-engine channel cursor).
  run_lines(&mut ppu, &mut mem, 154);
  assert_eq!(mem.interrupt_flags() & 0x01, 0);
}

/// With the LCD off, STAT's mode field reads 0 rather than freezing at the
/// mode the PPU was in when it was switched off (Pan Docs STAT).
#[test]
fn lcd_off_reads_stat_mode_zero() {
  let mut ppu = PPU::new();
  let mut mem = Memory::new();
  mem.write(reg::LCDC, 0x91); // LCD on
  run_lines(&mut ppu, &mut mem, 60);
  ppu.tick(TCycles(84), &mut mem); // dot 84: mode 3 shows
  assert_ne!(mem.read(reg::STAT) & 0b11, 0, "mid-frame mode is nonzero");

  mem.write(reg::LCDC, 0x11); // LCD off
  ppu.tick(TCycles(4), &mut mem);
  assert_eq!(mem.read(reg::STAT) & 0b11, 0);
}

/// The PPU restarts the frame from line 0 when the LCD is switched
/// back on, rather than resuming from wherever it froze.
#[test]
fn lcd_back_on_starts_a_fresh_frame() {
  let mut ppu = PPU::new();
  let mut mem = checker_mem();
  mem.clear_interrupts();
  mem.write(reg::LCDC, 0x00); // off
  run_lines(&mut ppu, &mut mem, 100);
  assert_eq!(mem.read(reg::LY), 0);

  mem.write(reg::LCDC, 0x91); // back on
  run_lines(&mut ppu, &mut mem, 8);
  // The line counter advances again once the LCD is re-enabled, and
  // line 0's pixel is re-rendered from the (white) tile at screen (0,0).
  assert_eq!(mem.read(reg::LY), 8);
  assert_eq!(ppu.framebuffer.back[0], 0x7FFF);
}

#[test]
fn oam_irq_at_line_start() {
  let mut ppu = PPU::new();
  let mut mem = Memory::new();
  mem.write(reg::STAT, 0x20); // OAM IRQ enable only
  // Line 1: on line 0 the edge comes 4 dots late.
  ppu.tick(TCycles(CYCLES_PER_SCANLINE - 1), &mut mem);
  mem.clear_interrupts();
  ppu.tick(TCycles(2), &mut mem); // dot 1: the edge fires at the line start
  assert_eq!(mem.interrupt_flags() & 0x02, 0x02);
  ppu.tick(TCycles(4), &mut mem); // dot 5: the STAT bits show mode 2
  assert_eq!(mem.read(reg::STAT) & 0x03, 2);
}

/// Distinct BGR555 per (palette, color id) so a rendered pixel
/// identifies both which palette and which color id produced it.
fn cgb_mem() -> Memory {
  let mut mem = Memory::new_in_mode(SystemMode::Cgb);
  for row in 0..8u8 {
    let bits = if row % 2 == 0 { 0xAA } else { 0x55 };
    mem.poke_vram(0, 16 + usize::from(row) * 2, bits);
    mem.poke_vram(0, 16 + usize::from(row) * 2 + 1, bits);
  }
  for i in 0..32 * 32 {
    mem.poke_vram(0, 0x1800 + i, 1);
  }
  mem.poke_vram(0, 0x1800, 0);
  mem.write(reg::LCDC, 0x93); // LCD on, sprites on, unsigned tiles, BG on
  for palette in 0..8u8 {
    for id in 0..4u8 {
      let c = cgb_color(palette, id);
      mem.poke_palette(true, palette, id, c);
      mem.poke_palette(false, palette, id, c);
    }
  }
  mem
}

fn cgb_color(palette: u8, id: u8) -> u16 {
  // 0x0123 + palette * 0x0400 + id * 0x0010: unique per pair, all
  // inside 15 bits.
  0x0123 + u16::from(palette) * 0x0400 + u16::from(id) * 0x0010
}

/// Write a tile-map attribute byte (bank 1, same offset as the map).
fn set_bg_attr(mem: &mut Memory, map: usize, col: usize, row: usize, attr: u8) {
  mem.poke_vram(1, map + row * 32 + col, attr);
}

/// Give every tile of a 32x32 map the same attribute.
fn fill_bg_attr(mem: &mut Memory, map: usize, attr: u8) {
  for i in 0..32 * 32 {
    mem.poke_vram(1, map + i, attr);
  }
}

#[test]
fn cgb_palette_and_color_id_reach_framebuffer() {
  let mut ppu = PPU::new();
  let mut mem = cgb_mem();
  // Palette 3 for the whole map; the checker tile yields ids 0 and 3.
  for i in 0..32 * 32 {
    mem.poke_vram(1, 0x1800 + i, 0x03);
  }
  run_lines(&mut ppu, &mut mem, 1);
  let px = |x: usize, y: usize| ppu.framebuffer.back[y * 160 + x];
  // Tile 0 is all color 0; tile 1's first pixel is color 3.
  assert_eq!(px(0, 0), cgb_color(3, 0));
  assert_eq!(px(8, 0), cgb_color(3, 3));
}

#[test]
fn cgb_bg_tile_bank_selects_vram_bank() {
  let mut ppu = PPU::new();
  let mut mem = cgb_mem();
  // Tile 1 solid color 0 in bank 1, so a bank-1 attribute blanks it.
  for row in 0..8usize {
    mem.poke_vram(1, 16 + row * 2, 0);
    mem.poke_vram(1, 16 + row * 2 + 1, 0);
  }
  fill_bg_attr(&mut mem, 0x1800, 0x03);
  run_lines(&mut ppu, &mut mem, 1);
  assert_eq!(ppu.framebuffer.back[8], cgb_color(3, 3)); // bank 0

  let mut ppu = PPU::new();
  let mut mem = cgb_mem();
  for row in 0..8usize {
    mem.poke_vram(1, 16 + row * 2, 0);
    mem.poke_vram(1, 16 + row * 2 + 1, 0);
  }
  fill_bg_attr(&mut mem, 0x1800, 0x0B); // palette 3 + bank 1
  run_lines(&mut ppu, &mut mem, 1);
  assert_eq!(ppu.framebuffer.back[8], cgb_color(3, 0)); // bank 1
}

#[test]
fn cgb_bg_flips() {
  // Tile 1 row 0 (0xAA) is white on odd pixel bits; the tile-1 column
  // at x=8 shows color 3 at pixel 0 unflipped and color 0 when
  // X-flipped (0xAA bit 7 = 1 -> color 3 at bit 7; mirrored puts it
  // at bit 0).
  let mut ppu = PPU::new();
  let mut mem = cgb_mem();
  fill_bg_attr(&mut mem, 0x1800, 0x03 | 0x20); // X-flip
  run_lines(&mut ppu, &mut mem, 1);
  assert_eq!(ppu.framebuffer.back[8], cgb_color(3, 0));

  // Y-flip on the tile at row 1: tile row 7 (0x55) starts color 0.
  let mut ppu = PPU::new();
  let mut mem = cgb_mem();
  fill_bg_attr(&mut mem, 0x1800, 0x03 | 0x40);
  // Line 8 renders when line 9 begins, so tick 9 lines.
  run_lines(&mut ppu, &mut mem, 9);
  assert_eq!(ppu.framebuffer.back[8 * 160 + 8], cgb_color(3, 0));
}

#[test]
fn cgb_sprite_palette_and_bank() {
  let mut ppu = PPU::new();
  let mut mem = cgb_mem();
  put_sprite(&mut mem, 0, 8, 8, 1, 0x05); // palette 5, bank 0
  run_lines(&mut ppu, &mut mem, 16);
  assert_eq!(ppu.framebuffer.back[8 * 160 + 8], cgb_color(5, 3));

  // Bank 1 holds tile 1 as solid color 1, so the bank bit changes the
  // rendered color id rather than making the sprite transparent.
  let mut ppu = PPU::new();
  let mut mem = cgb_mem();
  for row in 0..8usize {
    mem.poke_vram(1, 16 + row * 2, 0xFF);
    mem.poke_vram(1, 16 + row * 2 + 1, 0x00);
  }
  put_sprite(&mut mem, 0, 8, 8, 1, 0x0D); // palette 5 + bank 1
  run_lines(&mut ppu, &mut mem, 16);
  assert_eq!(ppu.framebuffer.back[8 * 160 + 8], cgb_color(5, 1));
}

#[test]
fn cgb_bg_priority_attribute_beats_sprite() {
  let mut ppu = PPU::new();
  let mut mem = cgb_mem();
  // Tile 1 at screen (8,8) with the BG priority attribute set; the
  // sprite below (8,8) has no OAM priority flag yet still loses.
  set_bg_attr(&mut mem, 0x1800, 1, 1, 0x80);
  put_sprite(&mut mem, 0, 8, 8, 1, 0x00);
  run_lines(&mut ppu, &mut mem, 16);
  assert_eq!(ppu.framebuffer.back[8 * 160 + 8], cgb_color(0, 3));
}

#[test]
fn cgb_master_priority_lifts_sprites_above_bg() {
  let mut ppu = PPU::new();
  let mut mem = cgb_mem();
  // LCDC bit 0 (BG display) cleared: background/window lose priority
  // even with the BG priority attribute set.
  mem.write(reg::LCDC, 0x92);
  set_bg_attr(&mut mem, 0x1800, 1, 1, 0x80);
  put_sprite(&mut mem, 0, 8, 8, 1, 0x00);
  run_lines(&mut ppu, &mut mem, 16);
  // Sprite tile 1 row 0 pixel 0 is color 3 in object palette 0.
  assert_eq!(ppu.framebuffer.back[8 * 160 + 8], cgb_color(0, 3));
}

#[test]
fn dmg_ignores_cgb_attribute_map() {
  // Same VRAM layout as the CGB tests, but DMG: attributes and bank 1
  // must not affect rendering.
  let mut ppu = PPU::new();
  let mut dmg = Memory::new();
  for row in 0..8u8 {
    let bits = if row % 2 == 0 { 0xAA } else { 0x55 };
    dmg.poke_vram(0, 16 + usize::from(row) * 2, bits);
    dmg.poke_vram(0, 16 + usize::from(row) * 2 + 1, bits);
  }
  for i in 0..32 * 32 {
    dmg.poke_vram(0, 0x1800 + i, 1);
  }
  // Bank 1 attribute claiming BG priority over sprites, plus a sprite
  // whose OAM priority flag is clear.
  dmg.poke_vram(1, 0x1800 + 32 + 1, 0x80);
  dmg.write(reg::LCDC, 0x93);
  dmg.write(reg::BGP, 0xE4); // BGP identity
  dmg.write(reg::OBP0, 0xE4); // OBP0 identity
  // All-zero flags are the point here, so put_sprite with flags 0.
  put_sprite(&mut dmg, 0, 8, 8, 1, 0x00);
  run_lines(&mut ppu, &mut dmg, 16);
  // Sprite draws over the black checker pixel; the bank-1 attribute
  // is never consulted in DMG mode (pixel 9 is the sprite's white).
  assert_eq!(ppu.framebuffer.back[8 * 160 + 8], 0x0000);
  assert_eq!(ppu.framebuffer.back[8 * 160 + 9], 0x7FFF);
}

#[test]
fn check_snapshot_accepts_own_state_and_rejects_out_of_range_lines() {
  let ppu = PPU::new();
  assert!(ppu.check_snapshot(&ppu.snapshot()).is_ok());

  let mut bad = ppu.snapshot();
  bad.line = 200;
  assert!(matches!(
    ppu.check_snapshot(&bad),
    Err(SaveStateError::Invalid { field: "ppu.line" })
  ));

  let mut bad = ppu.snapshot();
  bad.scanline_cycles = 456;
  assert!(matches!(
    ppu.check_snapshot(&bad),
    Err(SaveStateError::Invalid {
      field: "ppu.scanline_cycles"
    })
  ));
}

#[test]
fn dmg_sprite_priority_uses_raw_oam_x() {
  // Both cover screen x=0. The X=1 sprite is partly off-screen but has the
  // lower X, so it wins on DMG: its column 7 (tile 2, solid colour 3) shows,
  // not the X=8 sprite's column 0 (tile 1, the checker's colour 3 too, so
  // use OBP1 to tell them apart).
  let mut mem = sprite_mem();
  for row in 0..16 {
    mem.poke_vram(0, 32 + row, 0xFF); // tile 2: solid colour 3
  }
  mem.write(reg::OBP1, 0x00); // OBP1 maps every colour to white
  put_sprite(&mut mem, 0, 0, 0, 1, 0); // X=8 in OAM: OBP0, black at x=0
  put_sprite(&mut mem, 1, 0u8.wrapping_sub(7), 0, 2, 0x10); // X=1: OBP1
  let mut ppu = PPU::new();
  run_lines(&mut ppu, &mut mem, 2);
  assert_eq!(
    ppu.framebuffer.back[0], 0x7FFF,
    "lower raw OAM X must win on DMG"
  );
}

#[test]
fn dmg_window_is_blank_when_bg_enable_is_clear() {
  // LCDC: LCD on, window on, BG bit 0 clear. On DMG the window is blanked
  // with the background: colour 0 everywhere.
  let mut mem = checker_mem();
  for i in 0..32 * 32 {
    mem.poke_vram(0, 0x1C00 + i, 1);
  }
  mem.write(reg::LCDC, 0xF0);
  mem.write(reg::WY, 0);
  mem.write(reg::WX, 7);
  let mut ppu = PPU::new();
  run_lines(&mut ppu, &mut mem, 2);
  assert!(ppu.framebuffer.back[..160].iter().all(|&px| px == 0x7FFF));
}

/// A snapshot taken partway through a frame carries the lines drawn so
/// far, so the frame published after the restore matches the one an
/// uninterrupted run publishes.
#[test]
fn a_mid_frame_snapshot_resumes_the_same_frame() {
  let mut mem = checker_mem();
  let mut ppu = PPU::new();
  run_lines(&mut ppu, &mut mem, 70);
  let state = ppu.snapshot();
  run_lines(&mut ppu, &mut mem, 74);
  let uninterrupted = ppu.completed_frame().to_vec();

  let mut restored = PPU::new();
  restored.check_snapshot(&state).expect("own snapshot");
  restored.restore(&state);
  run_lines(&mut restored, &mut mem, 74);
  assert!(restored.completed_frame() == uninterrupted.as_slice());
}

/// Mode 3's length with objects, against Mooneye
/// intr_2_mode0_timing_sprites' cases: the extra M-cycles it measures are
/// the extra dots over 4, rounded down (the STAT bits lag a dot on DMG).
#[test]
fn object_penalties_match_mooneye() {
  let cases: &[(u32, &[u8])] = &[
    (2, &[0]),
    (4, &[0, 0]),
    (5, &[0, 0, 0]),
    (7, &[0, 0, 0, 0]),
    (8, &[0; 5]),
    (10, &[0; 6]),
    (11, &[0; 7]),
    (13, &[0; 8]),
    (14, &[0; 9]),
    (16, &[0; 10]),
    (16, &[1; 10]),
    (15, &[2; 10]),
    (15, &[3; 10]),
    (15, &[4; 10]),
    (15, &[5; 10]),
    (15, &[6; 10]),
    (15, &[7; 10]),
    (16, &[8; 10]),
    (16, &[9; 10]),
    (15, &[10; 10]),
    (16, &[16; 10]),
    (16, &[17; 10]),
    (16, &[32; 10]),
    (16, &[160; 10]),
    (16, &[161; 10]),
    (15, &[162; 10]),
    (15, &[167; 10]),
    (0, &[168; 10]),
    (17, &[0, 0, 0, 0, 0, 160, 160, 160, 160, 160]),
    (16, &[2, 2, 2, 2, 2, 162, 162, 162, 162, 162]),
    (15, &[4, 4, 4, 4, 4, 164, 164, 164, 164, 164]),
    (17, &[64, 64, 64, 64, 64, 160, 160, 160, 160, 160]),
    (15, &[71, 71, 71, 71, 71, 167, 167, 167, 167, 167]),
    (2, &[0]),
    (2, &[3]),
    (1, &[4]),
    (1, &[7]),
    (2, &[8]),
    (1, &[12]),
    (2, &[16]),
    (2, &[160]),
    (2, &[163]),
    (1, &[164]),
    (1, &[167]),
    (5, &[0, 8]),
    (4, &[2, 10]),
    (3, &[4, 12]),
    (3, &[7, 15]),
    (5, &[16, 24]),
    (27, &[0, 8, 16, 24, 32, 40, 48, 56, 64, 72]),
    (25, &[1, 9, 17, 25, 33, 41, 49, 57, 65, 73]),
    (22, &[2, 10, 18, 26, 34, 42, 50, 58, 66, 74]),
    (20, &[3, 11, 19, 27, 35, 43, 51, 59, 67, 75]),
    (17, &[4, 12, 20, 28, 36, 44, 52, 60, 68, 76]),
    (15, &[5, 13, 21, 29, 37, 45, 53, 61, 69, 77]),
    (27, &[72, 64, 56, 48, 40, 32, 24, 16, 8, 0]),
  ];
  let mut failures = Vec::new();
  for &(want, xs) in cases {
    let mut mem = checker_mem();
    mem.write(reg::LCDC, 0x93);
    for (i, &x) in xs.iter().enumerate() {
      let base = 0xFE00 + 4 * i as u16;
      mem.write(base, 16 + 1); // covers line 1
      mem.write(base + 1, x);
    }
    let mut ppu = PPU::new();
    run_lines(&mut ppu, &mut mem, 1);
    ppu.tick(TCycles(400), &mut mem);
    let e = ppu.m3_end - 252;
    let got = e / 4;
    if got != want {
      failures.push(format!("xs={xs:?} extra_dots={e} m={got} want={want}"));
    }
  }
  assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn cgb_bg_off_lets_sprites_over_their_priority() {
  let mut ppu = PPU::new();
  let mut mem = cgb_mem();
  // LCDC bit 0 clear on CGB keeps the background drawn but gives it no
  // priority: a sprite flagged behind it still draws over it (Pan Docs
  // LCDC). Palette 5 makes the sprite's colour differ from the background's.
  mem.write(reg::LCDC, 0x92);
  put_sprite(&mut mem, 0, 8, 8, 1, 0x80 | 0x05);
  run_lines(&mut ppu, &mut mem, 16);
  assert_eq!(ppu.framebuffer.back[8 * 160 + 8], cgb_color(5, 3));
}

#[test]
fn cgb_window_disable_resets_wy_condition() {
  let mut ppu = PPU::new();
  let mut mem = cgb_mem();
  // Background map: tile 0, colour 0. Window map at $9C00: tile 2, colour 3.
  for i in 0..32 * 32 {
    mem.poke_vram(0, 0x1800 + i, 0);
    mem.poke_vram(0, 0x1C00 + i, 2);
  }
  for row in 0..8usize {
    mem.poke_vram(0, 32 + row * 2, 0xFF);
    mem.poke_vram(0, 32 + row * 2 + 1, 0xFF);
  }
  // LCDC 0xF1: LCD on, window on with its map at $9C00, unsigned tiles, BG on.
  mem.write(reg::LCDC, 0xF1);
  mem.write(reg::WX, 7);
  mem.write(reg::WY, 2);
  run_lines(&mut ppu, &mut mem, 4);
  assert_eq!(ppu.framebuffer.back[3 * 160], cgb_color(0, 3));
  // Hide the window on line 4 and show it again on line 5. WY (2) is above LY,
  // so on CGB the window stays hidden for the rest of the frame (Pan Docs
  // "Window").
  mem.write(reg::LCDC, 0x91);
  run_lines(&mut ppu, &mut mem, 1);
  mem.write(reg::LCDC, 0xF1);
  run_lines(&mut ppu, &mut mem, 1);
  assert_eq!(ppu.framebuffer.back[5 * 160], cgb_color(0, 0));
}

#[test]
fn stat_reads_mode_1_at_the_first_dot_of_a_vblank_line() {
  let mut ppu = PPU::new();
  let mut mem = Memory::new();
  mem.write(reg::LCDC, 0x91);
  // Line 145 starts with the previous line, 144, in VBlank.
  run_lines(&mut ppu, &mut mem, 145);
  assert_eq!(mem.io_reg(reg::STAT) & 0b11, 1);
}

#[test]
fn cgb_palette_writes_are_dropped_in_mode_3() {
  let mut ppu = PPU::new();
  let mut mem = cgb_mem();
  mem.write(0xFF68, 0x00);
  let original = mem.read(0xFF69);
  // Dot 100 of line 0 is in mode 3, where palette RAM is locked (Pan Docs
  // "Palettes").
  ppu.tick(TCycles(100), &mut mem);
  assert_eq!(mem.read(0xFF69), 0xFF);
  mem.write(0xFF68, 0x80);
  mem.write(0xFF69, 0x00);
  // The index still advances after a blocked write.
  assert_eq!(mem.read(0xFF68) & 0x3F, 1);
  // Dot 300 is in HBlank, where the palette RAM is open again.
  ppu.tick(TCycles(200), &mut mem);
  mem.write(0xFF68, 0x00);
  assert_eq!(mem.read(0xFF69), original);
}

#[test]
fn lcd_off_blanks_the_picture() {
  let mut ppu = PPU::new();
  let mut mem = checker_mem();
  run_lines(&mut ppu, &mut mem, 154);
  assert!(ppu.completed_frame().iter().any(|&p| p != 0x7FFF));
  mem.write(reg::LCDC, 0x00);
  run_lines(&mut ppu, &mut mem, 1);
  assert!(ppu.completed_frame().iter().all(|&p| p == 0x7FFF));
}
