use super::{PPU, Lcdc, Memory, SystemMode, DMG_GRAY, reg, Framebuffer};

/// Tile-map coordinates for one background/window pixel fetch.
/// Bundles the five fetch parameters so the fetch helper stays
/// under the argument-count lint. Plain data: passed by value.
#[derive(Clone, Copy)]
struct TileFetch {
  map_base: usize,
  col: usize,
  row: usize,
  bit: usize,
  prow: usize,
}

/// One composed background/window pixel, already shaded.
struct Px {
  /// Color ID 0-3, which is what sprite priority compares against.
  id: u8,
  /// Final BGR555 framebuffer value (DMG gray or CGB palette color).
  color: u16,
  /// BG-to-OAM priority (CGB tile-map attribute bit 7): when set, this
  /// background pixel wins over sprites regardless of their OAM flag.
  /// Always false on DMG.
  prio: bool,
}

impl PPU {
  /// One background/window pixel: tile fetch, bit planes, and palette.
  ///
  /// Coordinates must already be wrapped so tile indices stay inside the
  /// 32x32 map. The pixel row/bit passed in are un-flipped; CGB
  /// attribute flips are applied here so callers don't repeat them.
  fn map_pixel(fetch: TileFetch, lcdc: Lcdc, bgp: u8, mem: &Memory) -> Px {
    let TileFetch {
      map_base,
      col,
      row,
      bit: pixel_bit,
      prow: pixel_row,
    } = fetch;
    debug_assert!(col < 32 && row < 32);
    let map_off = map_base + row * 32 + col;
    let tile = mem.vram_at(0, map_off);

    // CGB: the tile-map attribute bytes are a second map in VRAM bank 1
    // at the same offset (bank 1 $9800-$9FFF). They select the palette,
    // tile bank, and flips. DMG has no attributes, so it takes the DMG
    // gray path unchanged. Pan Docs "Tile Attributes": bit 0-2 palette,
    // bit 3 tile bank, bit 5 X flip, bit 6 Y flip, bit 7 BG-to-OAM
    // priority (bits are consumed below).
    let attr = match mem.mode() {
      SystemMode::Cgb => mem.vram_at(1, map_off),
      SystemMode::Dmg => 0,
    };
    let bank = (attr >> 3) & 0x01;
    let pixel_row = if attr & 0x40 != 0 {
      7 - pixel_row // Y flip
    } else {
      pixel_row
    };
    let pixel_bit = if attr & 0x20 != 0 {
      7 - pixel_bit // X flip
    } else {
      pixel_bit
    };

    // Tile data: unsigned $8000-bank, or signed $9000-bank. Pan Docs
    // "Tile Data": LCDC bit 4 picks the block. The signed $8800 block
    // holds tiles 0-127 forward from $9000 and 128-255 backwards, so
    // `0x1000 - (0x100 - tile) * 16` is the backward reach, and one
    // tile is 16 bytes (two bit planes). The attribute's bank bit picks
    // which of the two VRAM banks those 16 bytes come from.
    let tile_off = if lcdc.contains(Lcdc::TILE_DATA) {
      usize::from(tile) * 16
    } else if tile < 0x80 {
      0x1000 + usize::from(tile) * 16
    } else {
      0x1000 - (0x100 - usize::from(tile)) * 16
    };
    let b0 = mem.vram_at(bank, tile_off + pixel_row * 2);
    let b1 = mem.vram_at(bank, tile_off + pixel_row * 2 + 1);
    let id = ((b1 >> pixel_bit) & 1) << 1 | ((b0 >> pixel_bit) & 1);
    let color = if mem.mode() == SystemMode::Cgb {
      mem.bg_palette_color(attr & 0x07, id)
    } else {
      DMG_GRAY[usize::from((bgp >> (id * 2)) & 0x03)]
    };
    Px {
      id,
      color,
      prio: attr & 0x80 != 0,
    }
  }

  /// Render one background scanline into the framebuffer.
  ///
  /// `ly` is the 0-143 line that just completed. LCDC off leaves previous
  /// contents (timing keeps free-running, as before).
  ///
  /// A cleared LCDC.0 means two different things, chosen by `mem.mode()`
  /// below: Pan Docs "LCDC.0 -- BG & Window enable/priority". Read the
  /// comment at `blank_white` before touching either branch.
  pub(super) fn render_background_line(&mut self, ly: u8, mem: &Memory) {
    let lcdc = Lcdc::from_bits_truncate(mem.read(reg::LCDC));
    if !lcdc.contains(Lcdc::LCD_ON) {
      return;
    }
    let scy = usize::from(mem.read(reg::SCY));
    let scx = usize::from(mem.read(reg::SCX));
    let bgp = mem.read(reg::BGP);
    // Pan Docs "Tile Maps": the two 32x32 maps are $9800 and $9C00,
    // given here as VRAM-relative offsets with the invisible $8000 base
    // already subtracted ($9800 - $8000 = $1800, $9C00 - $8000 = $1C00).
    let map_base: usize = if lcdc.contains(Lcdc::BG_MAP) {
      0x1C00
    } else {
      0x1800
    };
    let y = (usize::from(ly) + scy) % 256;
    // LCDC.0 is a display bit on DMG and a master-priority bit on CGB.
    //
    // DMG, and CGB in compatibility mode: "When Bit 0 is cleared, both
    // background and window become blank (white), and the Window Display
    // Bit is ignored in that case. Only objects may still be displayed."
    //
    // CGB: "When Bit 0 is cleared, the background and window lose their
    // priority -- the objects will be always displayed on top of
    // background and window, independently of the priority flags in OAM
    // and BG Map attributes." The layers still *draw* there; only their
    // priority changes, which `render_sprites_line` already implements by
    // gating its behind-background test on `Lcdc::BG_ON`. Blanking the CGB
    // background here would erase the picture instead.
    let blank_white =
      !lcdc.contains(Lcdc::BG_ON) && mem.mode() == SystemMode::Dmg;
    for x in 0..Framebuffer::WIDTH {
      let px = if blank_white {
        // DMG with LCDC.0 clear: blank (white), only objects may draw.
        Px {
          id: 0,
          color: DMG_GRAY[0],
          prio: false,
        }
      } else {
        let sx = (x + scx) % 256;
        Self::map_pixel(
          TileFetch {
            map_base,
            col: sx / 8,
            row: y / 8,
            bit: 7 - sx % 8,
            prow: y % 8,
          },
          lcdc,
          bgp,
          mem,
        )
      };
      self.line_ids[x] = px.id;
      self.line_prio[x] = px.prio;
      self.framebuffer.back[usize::from(ly) * Framebuffer::WIDTH + x] =
        px.color;
    }
  }

  /// Render the window over the already-drawn background, if enabled and
  /// covering this line. Uses its own line counter (`win_line`).
  ///
  /// Returns whether any window pixel was actually drawn. That is what
  /// gates the counter's increment, because the counter is not a
  /// scanline counter but a window-row counter: Pan Docs "Window"
  /// ("Window rendering criteria") — "If this process doesn't happen,
  /// the Window's 'tilemap Y coordinate' does not increase; so, if the
  /// Window is hidden (by any means) on a given scanline, the row of
  /// pixels rendered the next time it's shown will be the same as if it
  /// had not been hidden in the first place."
  ///
  /// A line draws nothing when the window is off (LCDC bit 5, or the LCD
  /// as a whole is off) or when `WX` pushes it past the right edge of the
  /// screen (`start_x >= 160`). Both are "hidden" for this purpose, so
  /// both must leave `win_line` alone.
  pub(super) fn render_window_line(&mut self, ly: u8, mem: &Memory) -> bool {
    let lcdc = Lcdc::from_bits_truncate(mem.read(reg::LCDC));
    // On DMG, LCDC.0 clear blanks the window as well as the background, and
    // the window-enable bit is ignored (Pan Docs "LCDC": "When Bit 0 is
    // cleared, both background and window become blank (white), and the
    // Window Display Bit is ignored in that case").
    let dmg_bg_off = !lcdc.contains(Lcdc::BG_ON) && mem.mode() == SystemMode::Dmg;
    if !lcdc.contains(Lcdc::LCD_ON | Lcdc::WINDOW_ON) || dmg_bg_off {
      return false;
    }
    let wx = mem.read(reg::WX);
    // Window pixels appear at screen x >= WX-7. The -7 is Pan Docs
    // "Window": the window is drawn starting 7 pixels left of WX, so
    // WX < 7 pushes the window's left columns off-screen and
    // `saturating_sub` is what keeps that arithmetic unsigned.
    let start_x = usize::from(wx.saturating_sub(7));
    if start_x >= Framebuffer::WIDTH {
      return false;
    }
    let bgp = mem.read(reg::BGP);
    // Same two map offsets as the background (Pan Docs "Tile Maps"),
    // LCDC bit 6 choosing $9C00 here. The window map starts at row
    // `win_line / 8` because the window's own line counter, not LY, is
    // the vertical coordinate inside the window.
    let map_base: usize = if lcdc.contains(Lcdc::WINDOW_MAP) {
      0x1C00
    } else {
      0x1800
    };
    let tile_row = usize::from(self.win_line) / 8;
    let pixel_row = usize::from(self.win_line) % 8;
    for x in start_x..Framebuffer::WIDTH {
      // Window-internal column (0 at the window's left edge, which may
      // sit left of the screen when WX < 7). Pan Docs "Window": the
      // horizontal fetch coordinate is screen x plus the same 7-pixel
      // offset, so a window pushed off-screen starts past column 0.
      let wx_px = x + 7 - usize::from(wx);
      let px = Self::map_pixel(
        TileFetch {
          map_base,
          col: wx_px / 8,
          row: tile_row,
          bit: 7 - wx_px % 8,
          prow: pixel_row,
        },
        lcdc,
        bgp,
        mem,
      );
      self.line_ids[x] = px.id;
      self.line_prio[x] = px.prio;
      self.framebuffer.back[usize::from(ly) * Framebuffer::WIDTH + x] =
        px.color;
    }
    true
  }

  /// OAM-selected sprites covering column `x`, in drawing-priority
  /// order. CGB priority is OAM order only ("The earlier the object,
  /// the higher its priority", Pan Docs "Object Priority and
  /// Conflicts"); non-CGB is smallest X first, with OAM order breaking
  /// ties (the strict `<` keeps the earlier index — `<=` would silently
  /// reverse tie order). `selected` arrives in OAM order from the scan.
  /// Returns the ordered indices plus how many.
  pub(super) fn sprite_draw_order(
    selected: &[u8; 10],
    count: usize,
    x: u8,
    cgb: bool,
    mem: &Memory,
  ) -> ([u8; 10], usize) {
    let mut ord = [0u8; 10];
    let mut nord = 0usize;
    if cgb {
      for &sel in selected.iter().take(count) {
        let sx = mem.sprite(usize::from(sel)).1.wrapping_sub(8);
        if x.wrapping_sub(sx) < 8 {
          ord[nord] = sel;
          nord += 1;
        }
      }
      return (ord, nord);
    }
    let mut taken = [false; 10];
    loop {
      let mut best: Option<usize> = None; // slot in `selected`
      let mut best_x = 0u8;
      for (slot, &sel) in selected.iter().take(count).enumerate() {
        if taken[slot] {
          continue;
        }
        // Priority compares the raw OAM X: an X=1 sprite (partly off the
        // left edge) beats an X=8 one. The wrapped value only decides
        // whether the sprite covers this pixel.
        let raw_x = mem.sprite(usize::from(sel)).1;
        let covers = x.wrapping_sub(raw_x.wrapping_sub(8)) < 8;
        let lower = best.is_none() || raw_x < best_x;
        if covers && lower {
          best = Some(slot);
          best_x = raw_x;
        }
      }
      let Some(slot) = best else {
        break;
      };
      taken[slot] = true;
      ord[nord] = selected[slot];
      nord += 1;
    }
    (ord, nord)
  }

  /// Render sprites over the composed background/window line.
  ///
  /// OAM scan takes the first 10 sprites covering the line, in OAM
  /// order. Per pixel, drawing priority picks the owner: CGB uses OAM
  /// order only, DMG uses lowest X (ties keep the earlier sprite);
  /// transparent pixels fall through to the next sprite, and color 0
  /// with no sprite behind leaves the background.
  ///
  /// Priority differs by mode. DMG: the OAM behind-BG flag (bit 7)
  /// loses to any nonzero background ID. CGB: sprites sit below
  /// background/window unless LCDC bit 0 is set and either the OAM
  /// flag or the background's own priority attribute says so, in which
  /// case only background color 0 lets the sprite through.
  pub(super) fn render_sprites_line(&mut self, ly: u8, mem: &Memory) {
    let lcdc = Lcdc::from_bits_truncate(mem.read(reg::LCDC));
    if !lcdc.contains(Lcdc::LCD_ON | Lcdc::SPRITES_ON) {
      return;
    }
    let tall = lcdc.contains(Lcdc::TALL_SPRITES);
    let height: u8 = if tall { 16 } else { 8 };

    // OAM scan (order matters: first 10 covering the line win). The
    // ten-sprite-per-line cap is a hardware pipeline limit, and the
    // winners are chosen during the scan in OAM index order, not by X:
    // a later, lower-X sprite that falls outside the cap is simply
    // dropped (Pan Docs "Sprites": up to ten sprites per line, the
    // first ten found in OAM order).
    let mut selected = [0u8; 10];
    let mut count = 0usize;
    for i in 0..40u8 {
      // Sprite rows are [oam_y - 16, oam_y - 16 + height).
      if ly.wrapping_sub(mem.sprite(usize::from(i)).0.wrapping_sub(16)) < height
        && count < 10
      {
        selected[count] = i;
        count += 1;
      }
    }

    let cgb = mem.mode() == SystemMode::Cgb;
    for x in 0u8..160 {
      // Drawing priority decides which overlapping sprite owns the
      // pixel, and transparent pixels fall through to the next sprite
      // in priority order (the object pixel is "the first
      // non-transparent pixel encountered when iterating over objects
      // sorted by their drawing priority", Pan Docs "Object Priority
      // and Conflicts"). Ordered by the helper above; fetched below.
      let (ord, nord) = Self::sprite_draw_order(&selected, count, x, cgb, mem);
      // First opaque pixel in priority order wins the object layer.
      let mut obj: Option<(u8, u8)> = None; // (color, flags)
      for &sel in ord.iter().take(nord) {
        let i = usize::from(sel);
        let (oam_y, _, tile_index, flags) = mem.sprite(i);
        let mut row = ly.wrapping_sub(oam_y.wrapping_sub(16));
        if flags & 0x40 != 0 {
          row = height - 1 - row;
        }
        // 8x16 sprites (Pan Docs "Sprites"): bit 0 of the tile index is
        // ignored, so a pair always starts at the even tile and the odd
        // tile is its bottom half. The Y flip above mirrors the whole
        // 16-pixel sprite *before* this split, which is why it is written
        // as `height - 1 - row` rather than as a per-tile `7 - row`: a
        // Y-flipped 8x16 sprite's top screen row comes from the odd tile's
        // bottom row. Flipping inside each tile instead would show the
        // even tile's bottom row there, and the sprite would read as the
        // wrong tile upside down.
        let mut tile = tile_index;
        if tall {
          tile = (tile & 0xFE) | u8::from(row >= 8);
          row %= 8;
        }
        // Leftmost column reads bit 7; X-flip mirrors the column. Pan
        // Docs "Sprites": OAM byte 1 stores screen X + 8, so sprite X 0
        // is byte value 8 and bit 7 of a bit plane is the sprite's
        // leftmost column; OAM byte 3 bit 5 is the X flip. The `- 8`
        // below strips that offset back into screen space.
        let col = x.wrapping_sub(mem.sprite(i).1.wrapping_sub(8));
        let bit = if flags & 0x20 != 0 { col } else { 7 - col };
        // CGB sprites carry a VRAM bank bit; DMG sprites read bank 0.
        // Pan Docs "Sprites" OAM byte 3: bit 3 is "Tile VRAM-Bank", and
        // it is a CGB-mode-only bit. DMG leaves it unused, so reading it
        // there would fetch sprites from a bank no DMG title fills.
        let bank = if cgb { (flags >> 3) & 0x01 } else { 0 };
        let off = usize::from(tile) * 16 + usize::from(row) * 2;
        let byte = mem.vram_at(bank, off);
        let sample = mem.vram_at(bank, off + 1);
        let color = ((sample >> bit) & 1) << 1 | ((byte >> bit) & 1);
        if color != 0 {
          obj = Some((color, flags));
          break;
        }
      }
      let Some((color, flags)) = obj else {
        continue;
      };
      // Priority. In CGB mode the master bit (LCDC bit 0) puts sprites
      // on top unconditionally; otherwise the sprite sits behind
      // background/window color 1-3 when it claims so *or* when the
      // background pixel's own priority attribute does. DMG uses only
      // the OAM flag, against any nonzero background ID.
      // Pan Docs "Sprites" gives both matrices; Gekkio's notes pin the
      // CGB detail that only BG colors 1-3 beat a sprite (BG color 0
      // is transparent itself, so it never wins either way).
      let bg = usize::from(x);
      let behind = if cgb {
        lcdc.contains(Lcdc::BG_ON)
          && (flags & 0x80 != 0 || self.line_prio[bg])
          && self.line_ids[bg] != 0
      } else {
        flags & 0x80 != 0 && self.line_ids[bg] != 0
      };
      if behind {
        continue;
      }
      // Pan Docs "Sprites" OAM byte 3 splits by mode: bits 0-2 are the
      // CGB object palette (0-7) and bit 4 is the DMG OBP0/OBP1
      // select. The same byte therefore means two different things,
      // which is why the two branches read different fields of it.
      let out = if cgb {
        mem.obj_palette_color(flags & 0x07, color)
      } else {
        let pal = mem.read(if flags & 0x10 != 0 {
          reg::OBP1
        } else {
          reg::OBP0
        });
        DMG_GRAY[usize::from((pal >> (color * 2)) & 0x03)]
      };
      // The bare 160 below (and the loop bound above) is
      // Framebuffer::WIDTH spelled out; both are 160 today.
      self.framebuffer.back[usize::from(ly) * 160 + bg] = out;
    }
  }
}
