//! Mode 3, dot by dot: the background/window fetcher, the two pixel FIFOs,
//! object fetches and the window trigger. Mode 3 ends when the 160th pixel
//! is out, so its length comes from the work done, and register writes
//! during mode 3 take effect on the pixels still to come.
//!
//! The model follows SameBoy's `display.c` (MIT): a fetcher of six one-dot
//! steps and a push, a background FIFO that starts each line with eight
//! junk pixels, SCX's low bits dropped by an X position that starts at -16,
//! and object fetches that wait for the fetcher's high-byte step.

// Positions are small signed numbers converted to bytes and back on purpose.
#![allow(
  clippy::cast_possible_truncation,
  clippy::cast_sign_loss,
  clippy::cast_possible_wrap
)]

use super::{DMG_GRAY, Lcdc, Memory, SystemMode, reg};

/// One background or window pixel in the FIFO.
#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)]
struct BgPx {
  /// Colour ID 0-3.
  id: u8,
  /// CGB palette (tile attribute bits 0-2).
  pal: u8,
  /// CGB BG-to-OAM priority (tile attribute bit 7).
  prio: bool,
}

/// One object pixel in the FIFO. ID 0 is transparent.
#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)]
struct ObjPx {
  id: u8,
  /// DMG: OBP1 when 1. CGB: the object palette.
  pal: u8,
  /// OAM attribute bit 7: behind background colours 1-3.
  behind: bool,
  /// Drawing priority on CGB: the OAM index (lower wins).
  oam: u8,
}

/// A popped pixel waiting to be coloured: the LCD applies the palettes a
/// few dots after the FIFO pops it.
#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)]
struct Pending {
  x: u8,
  bg: BgPx,
  bg_id: u8,
  obj: Option<ObjPx>,
  age: u8,
}

/// A [`Pending`] pixel packed into a word, as the queue holds it: a word is
/// cheaper to store and move than the struct, and colouring reads two
/// fields. Bits: X 0-7, BG colour ID 8-9, BG palette 10-12, BG priority 13,
/// drawn BG ID 14-15, object present 16, object ID 17-18, object palette
/// 19-21, behind 22, OAM index 23-28.
#[derive(Clone, Copy)]
struct Packed(u32);

impl Packed {
  const OBJ: u32 = 1 << 16;

  fn new(x: u8, bg: BgPx, bg_id: u8, obj: Option<ObjPx>) -> Packed {
    let mut w = u32::from(x)
      | u32::from(bg.id) << 8
      | u32::from(bg.pal) << 10
      | u32::from(bg.prio) << 13
      | u32::from(bg_id) << 14;
    if let Some(o) = obj {
      w |= Packed::OBJ
        | u32::from(o.id) << 17
        | u32::from(o.pal) << 19
        | u32::from(o.behind) << 22
        | u32::from(o.oam) << 23;
    }
    Packed(w)
  }

  /// Pack a deserialized pixel, if each field fits its bits (all mode 3
  /// ever stores do).
  fn pack(p: &Pending) -> Option<Packed> {
    let o = p.obj.unwrap_or_default();
    let fits = p.bg.id < 4
      && p.bg.pal < 8
      && p.bg_id < 4
      && o.id < 4
      && o.pal < 8
      && o.oam < 64;
    fits.then(|| Packed::new(p.x, p.bg, p.bg_id, p.obj))
  }

  fn field(self, at: u32, bits: u32) -> u8 {
    ((self.0 >> at) & ((1 << bits) - 1)) as u8
  }

  fn unpack(self, age: u8) -> Pending {
    Pending {
      x: self.field(0, 8),
      bg: BgPx {
        id: self.field(8, 2),
        pal: self.field(10, 3),
        prio: self.0 & 1 << 13 != 0,
      },
      bg_id: self.field(14, 2),
      obj: (self.0 & Packed::OBJ != 0).then(|| ObjPx {
        id: self.field(17, 2),
        pal: self.field(19, 3),
        behind: self.0 & 1 << 22 != 0,
        oam: self.field(23, 6),
      }),
      age,
    }
  }
}

/// Pixels popped but not yet coloured: a slot per dot of the colour delay
/// instead of a `Vec`, so colouring the oldest is no shift of the rest.
///
/// At most one pixel is popped a dot, and each is coloured exactly
/// [`PendingQueue::DELAY`] dots later. So a pixel popped at `clock` value
/// `c` lives in slot `c & 7` until clock `c + 7`, and each dot has at most
/// one pixel to colour, in a known slot. It serializes exactly as the
/// `Vec<Pending>` it replaced (oldest first, with explicit ages), so save
/// states are unchanged.
#[derive(Clone, Debug, Default)]
struct PendingQueue {
  /// The pixels by `clock & 7` at their pop, packed (see [`Packed`]).
  buf: [u32; 8],
  /// Bit `i`: slot `i` holds a pixel.
  full: u8,
  /// Dots since an arbitrary origin, wrapping.
  clock: u8,
}

impl PendingQueue {
  /// Dots from a pixel's pop to its colouring (the `Vec`'s age > 6).
  const DELAY: u8 = 7;

  fn is_empty(&self) -> bool {
    self.full == 0
  }

  /// Add a pixel popped now (age 0).
  fn push(&mut self, p: Packed) {
    let slot = self.clock & 7;
    debug_assert_eq!(self.full & (1 << slot), 0);
    self.buf[usize::from(slot)] = p.0;
    self.full |= 1 << slot;
  }

  /// Advance a dot and take the pixel that is now old enough, if any.
  fn tick(&mut self) -> Option<Packed> {
    self.clock = self.clock.wrapping_add(1);
    let slot = self.clock.wrapping_sub(PendingQueue::DELAY) & 7;
    let bit = 1 << slot;
    if self.full & bit == 0 {
      return None;
    }
    self.full &= !bit;
    Some(Packed(self.buf[usize::from(slot)]))
  }
}

impl serde::Serialize for PendingQueue {
  fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
    // Oldest first, as the `Vec` held them, with their ages.
    let pixels: Vec<Pending> = (0..PendingQueue::DELAY)
      .rev()
      .filter_map(|age| {
        let slot = self.clock.wrapping_sub(age) & 7;
        (self.full & (1 << slot) != 0)
          .then(|| Packed(self.buf[usize::from(slot)]).unpack(age))
      })
      .collect();
    pixels.serialize(s)
  }
}

impl<'de> serde::Deserialize<'de> for PendingQueue {
  fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
    // Between dots each waiting pixel is 0-6 dots old, one pixel per age.
    let mut q = PendingQueue::default();
    for p in Vec::<Pending>::deserialize(d)? {
      let slot = 0u8.wrapping_sub(p.age) & 7;
      if p.age >= PendingQueue::DELAY || q.full & (1 << slot) != 0 {
        return Err(serde::de::Error::custom("invalid pending pixel ages"));
      }
      let packed = Packed::pack(&p)
        .ok_or_else(|| serde::de::Error::custom("invalid pending pixel"))?;
      q.buf[usize::from(slot)] = packed.0;
      q.full |= 1 << slot;
    }
    Ok(q)
  }
}

/// The LCD registers mode 3 reads, sampled once per run of dots: memory
/// cannot change between two dots of one tick, as the CPU only accesses
/// it between ticks.
#[derive(Clone, Copy)]
struct Regs {
  lcdc: Lcdc,
  scx: u8,
  scy: u8,
  wx: u8,
  cgb: bool,
}

impl Regs {
  fn sample(mem: &Memory) -> Self {
    Self {
      lcdc: Lcdc::from_bits_truncate(mem.io_reg(reg::LCDC)),
      scx: mem.io_reg(reg::SCX),
      scy: mem.io_reg(reg::SCY),
      wx: mem.io_reg(reg::WX),
      cgb: mem.mode() == SystemMode::Cgb,
    }
  }
}

/// The fetcher's steps, one dot each. `HighT2` falls through to `Push`.
const TILE_T1: u8 = 0;
const HIGH_T2: u8 = 5;
const PUSH: u8 = 6;

/// An object fetch in progress: the dot it is on (0-5) and the object.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
struct ObjFetch {
  dot: u8,
  obj: usize,
}

/// Mode 3 state for one line.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[allow(clippy::struct_excessive_bools)] // Each is a hardware latch.
pub(super) struct Mode3 {
  /// X position of the next pixel, from -16. Pixels popped at negative
  /// positions are dropped (the junk and SCX's fine scroll).
  pos: i16,
  /// Next framebuffer column.
  lcd_x: u8,
  bg: [BgPx; 8],
  bg_len: u8,
  bg_head: u8,
  obj: [ObjPx; 8],
  obj_len: u8,
  obj_head: u8,
  /// Fetcher step, `TILE_T1` to `PUSH`.
  fetch: u8,
  /// Tile map address the fetcher reads next (VRAM offset).
  map_addr: usize,
  tile: u8,
  attr: u8,
  lo: u8,
  hi: u8,
  /// The fetcher is fetching the window.
  window: bool,
  /// The window was triggered on this line (stays set; cleared if LCDC
  /// turns the window off mid-line).
  wx_triggered: bool,
  /// The pixel after a window start is the first popped since (`SameBoy`
  /// `window_is_being_fetched`).
  window_fetching: bool,
  window_tile_x: u8,
  /// The line's objects (OAM index, X), up to ten, in fetch order: lowest
  /// X first, then lowest OAM index.
  objs: [(u8, u8); 10],
  n_objs: usize,
  next_obj: usize,
  obj_fetch: Option<ObjFetch>,
  obj_flags: u8,
  obj_lo: u8,
  /// Whether an object fetch is under way (the CGB fetcher's X differs).
  during_obj_fetch: bool,
  /// Popped pixels not yet coloured, oldest first.
  pending: PendingQueue,
  /// Dots to wait before the next pipeline step.
  stall: u8,
  /// Mode 3 has drawn its 160 pixels.
  pub(super) done: bool,
}

impl Mode3 {
  /// Mode 3's start: the OAM scan's result and an FIFO of eight junk
  /// pixels. `objs` are the objects on the line in OAM order.
  pub(super) fn new(objs: &[u8], mem: &Memory) -> Self {
    let mut list = [(0u8, 0u8); 10];
    let n = objs.len().min(10);
    for (slot, &i) in list.iter_mut().zip(objs) {
      *slot = (i, mem.sprite(usize::from(i)).1);
    }
    // Stable sort by X keeps OAM order among equal X.
    list[..n].sort_by_key(|&(_, x)| x);
    Self {
      pos: -16,
      lcd_x: 0,
      bg: [BgPx::default(); 8],
      bg_len: 8,
      bg_head: 0,
      obj: [ObjPx::default(); 8],
      obj_len: 0,
      obj_head: 0,
      fetch: TILE_T1,
      map_addr: 0,
      tile: 0,
      attr: 0,
      lo: 0,
      hi: 0,
      window: false,
      wx_triggered: false,
      window_fetching: false,
      window_tile_x: 0,
      objs: list,
      n_objs: n,
      next_obj: 0,
      obj_fetch: None,
      obj_flags: 0,
      obj_lo: 0,
      during_obj_fetch: false,
      pending: PendingQueue::default(),
      stall: 0,
      done: false,
    }
  }

  /// Whether every field is one a line can produce. A deserialized state may
  /// hold anything, and the pipeline indexes with these fields unchecked.
  pub(super) fn is_valid(&self) -> bool {
    let bg_fits = self.bg.iter().all(|p| p.id < 4 && p.pal < 8);
    let obj_fits = self.obj.iter().all(|p| p.id < 4 && p.pal < 8 && p.oam < 40);
    // A fetch is always of the next object, and counts dots 0 to 5.
    let fetch_fits = self.obj_fetch.is_none_or(|f| {
      f.dot <= 5 && f.obj == self.next_obj && f.obj < self.n_objs
    });
    (-16..=160).contains(&self.pos)
      && i16::from(self.lcd_x) == self.pos.max(0)
      && self.done == (self.pos == 160)
      && self.bg_len <= 8
      && self.bg_head < 8
      && self.obj_len <= 8
      && self.obj_head < 8
      && self.fetch <= PUSH
      && self.map_addr < 0x2000
      && self.window_tile_x < 32
      && self.n_objs <= self.objs.len()
      && self.next_obj <= self.n_objs
      && self.objs.iter().all(|&(index, _)| index < 40)
      && self.stall <= 2
      && bg_fits
      && obj_fits
      && fetch_fits
  }

  /// The X the next object must have to be fetched now (`SameBoy`
  /// `x_for_object_match`): objects at X=0 are fetched before any pixel.
  fn x_for_object_match(&self) -> u8 {
    let x = self.pos + 8;
    if x < 0 { 0 } else { x as u8 }
  }

  /// Run dots while the pipeline is busy (drawing, or colouring the last
  /// pixels), at most `max`, and return how many ran. `start` is the line's
  /// dot the run starts on; `m3_end` takes the dot after the one mode 3
  /// ends on, if still unset. `ly` is the line, `window_y` the window's
  /// line counter (incremented here when the window starts), `wy_triggered`
  /// the latched WY condition, and `line` the framebuffer row to draw into.
  ///
  /// The palette-write glitch is cleared after each dot, as it lasts one.
  #[allow(clippy::too_many_arguments)]
  pub(super) fn run(
    &mut self,
    max: u32,
    start: u32,
    m3_end: &mut u32,
    ly: u8,
    window_y: &mut u8,
    wy_triggered: bool,
    line: &mut [u16],
    mem: &mut Memory,
  ) -> u32 {
    let r = Regs::sample(mem);
    let mut n = 0;
    while n < max && (!self.done || self.colouring()) {
      self.dot(r, ly, window_y, wy_triggered, line, mem);
      n += 1;
      if self.done && *m3_end == u32::MAX {
        *m3_end = start + n;
      }
      mem.clear_palette_glitch();
    }
    n
  }

  /// Run one dot.
  fn dot(
    &mut self,
    r: Regs,
    ly: u8,
    window_y: &mut u8,
    wy_triggered: bool,
    line: &mut [u16],
    mem: &Memory,
  ) {
    let cgb = r.cgb;
    self.colour_pending(cgb, line, mem);
    if self.done {
      return;
    }
    if self.stall > 0 {
      self.stall -= 1;
      return;
    }
    // One call site for the fetcher, so that it inlines into the loop.
    if self.step(r, ly, window_y, wy_triggered, mem) {
      self.advance_fetcher(r, ly, *window_y, mem);
    }
    // Only drawing a pixel moves `pos`, and it is checked here after the
    // dot's fetcher step.
    if self.pos == 160 {
      self.done = true;
    }
  }

  /// The dot's object fetch, object wait or pixel. Returns whether the
  /// background fetcher then advances this dot.
  fn step(
    &mut self,
    r: Regs,
    ly: u8,
    window_y: &mut u8,
    wy_triggered: bool,
    mem: &Memory,
  ) -> bool {
    let (lcdc, cgb) = (r.lcdc, r.cgb);
    if let Some(f) = self.obj_fetch {
      return self.object_fetch_dot(r, f, ly, mem);
    }

    self.check_window(r, window_y, wy_triggered);

    // Objects: drop the ones passed, then fetch one matching this X.
    let match_x = self.x_for_object_match();
    while self.next_obj < self.n_objs && self.objs[self.next_obj].1 < match_x {
      self.next_obj += 1;
    }
    let objs_on = lcdc.contains(Lcdc::SPRITES_ON) || cgb;
    if objs_on
      && self.next_obj < self.n_objs
      && self.objs[self.next_obj].1 == match_x
    {
      // Set from the wait to the low-byte read (SameBoy
      // `during_object_fetch`): the CGB fetcher's X differs meanwhile.
      self.during_obj_fetch = true;
      if self.fetch < HIGH_T2 || self.bg_len == 0 {
        return true;
      }
      let f = ObjFetch {
        dot: 0,
        obj: self.next_obj,
      };
      return self.object_fetch_dot(r, f, ly, mem);
    }

    self.render_pixel(r);
    true
  }

  /// One dot of an object fetch: six dots, the fetcher still running on
  /// the first two (the caller advances it when this returns true), the
  /// row overlaid on the object FIFO at the end.
  fn object_fetch_dot(
    &mut self,
    r: Regs,
    mut f: ObjFetch,
    ly: u8,
    mem: &Memory,
  ) -> bool {
    let (index, _) = self.objs[f.obj];
    let cgb = r.cgb;
    let mut advance = false;
    match f.dot {
      0 => advance = true,
      1 => {
        // The fetcher's step reads no object state, so it can follow this.
        advance = true;
        self.obj_flags = mem.sprite(usize::from(index)).3;
      }
      3 => {
        self.during_obj_fetch = false;
        let addr = self.object_row_address(r, index, ly, mem);
        self.obj_lo = mem
          .vram_at(usize::from(addr >> 13) as u8, usize::from(addr & 0x1FFF));
      }
      5 => {
        let addr = self.object_row_address(r, index, ly, mem) + 1;
        let hi = mem
          .vram_at(usize::from(addr >> 13) as u8, usize::from(addr & 0x1FFF));
        self.overlay_object(self.obj_lo, hi, index, cgb);
        self.next_obj += 1;
        self.obj_fetch = None;
        return false;
      }
      _ => {}
    }
    f.dot += 1;
    self.obj_fetch = Some(f);
    advance
  }

  /// VRAM address (bank in bit 13) of an object's row on this line.
  fn object_row_address(
    &self,
    r: Regs,
    index: u8,
    ly: u8,
    mem: &Memory,
  ) -> u16 {
    let (y, _, tile, _) = mem.sprite(usize::from(index));
    let flags = self.obj_flags;
    let tall = r.lcdc.contains(Lcdc::TALL_SPRITES);
    let mask = if tall { 0x0F } else { 0x07 };
    let mut row = ly.wrapping_sub(y.wrapping_sub(16)) & mask;
    if flags & 0x40 != 0 {
      row ^= mask;
    }
    let tile = if tall { tile & 0xFE } else { tile };
    let mut addr = u16::from(tile) * 16 + u16::from(row) * 2;
    if r.cgb && flags & 0x08 != 0 {
      addr += 0x2000;
    }
    addr
  }

  /// Overlay an object row on the object FIFO: a pixel lands where the
  /// FIFO is transparent, or on CGB over a pixel of a later OAM index.
  fn overlay_object(&mut self, mut lo: u8, mut hi: u8, index: u8, cgb: bool) {
    while self.obj_len < 8 {
      let at = (self.obj_head + self.obj_len) & 7;
      self.obj[usize::from(at)] = ObjPx::default();
      self.obj_len += 1;
    }
    let flags = self.obj_flags;
    let pal = if cgb { flags & 0x07 } else { (flags >> 4) & 1 };
    let priority = if cgb { index } else { 0 };
    let flip = flags & 0x20 != 0;
    for i in (0..8u8).rev() {
      let id = (lo >> 7) | ((hi >> 7) << 1);
      let slot = if flip { 7 - i } else { i };
      let slot = 7 - slot;
      let target = &mut self.obj[usize::from((self.obj_head + slot) & 7)];
      if id != 0 && (target.id == 0 || target.oam > priority) {
        *target = ObjPx {
          id,
          pal,
          behind: flags & 0x80 != 0,
          oam: priority,
        };
      }
      lo <<= 1;
      hi <<= 1;
    }
  }

  /// Start the window when WX matches the next pixel.
  fn check_window(&mut self, r: Regs, window_y: &mut u8, wy_triggered: bool) {
    let cgb = r.cgb;
    if self.wx_triggered || !wy_triggered || !r.lcdc.contains(Lcdc::WINDOW_ON) {
      return;
    }
    let wx = r.wx;
    let pos8 = self.pos as u8;
    let activate = if wx == 0 {
      // WX=0 starts the window at once, with SCX's fine scroll in play.
      self.pos == -7
        || (self.pos == -16 && r.scx & 7 != 0)
        || (-15..=-8).contains(&self.pos)
    } else {
      wx < 166 + u8::from(cgb) && wx == pos8.wrapping_add(7)
    };
    if activate {
      *window_y = window_y.wrapping_add(1);
      self.window_tile_x = 0;
      self.bg_len = 0;
      self.bg_head = 0;
      self.wx_triggered = true;
      self.fetch = TILE_T1;
      self.window = true;
      self.window_fetching = true;
      // Starting the window costs two dots more than the refetch itself
      // (fitted to Gambatte's window m3stat tests).
      self.stall = 2;
    }
  }

  /// Pop one pixel from the FIFOs and draw it if it is on screen.
  fn render_pixel(&mut self, r: Regs) {
    let (lcdc, cgb) = (r.lcdc, r.cgb);
    // Nothing renders while an object at X=0 is still to be fetched.
    let objs_on = lcdc.contains(Lcdc::SPRITES_ON) || cgb;
    if objs_on && self.next_obj < self.n_objs && self.objs[self.next_obj].1 == 0
    {
      return;
    }
    if self.bg_len == 0 {
      return;
    }
    let bg = self.bg[usize::from(self.bg_head)];
    self.bg_head = (self.bg_head + 1) & 7;
    self.bg_len -= 1;
    let obj = if self.obj_len > 0 {
      let o = self.obj[usize::from(self.obj_head)];
      self.obj_head = (self.obj_head + 1) & 7;
      self.obj_len -= 1;
      Some(o)
    } else {
      None
    };

    // SCX's fine scroll: positions -16 to -9 jump to -8 once their low
    // bits match SCX's.
    if (-16..=-9).contains(&self.pos) {
      let scx = r.scx & 7;
      if (self.pos as u8) & 7 == scx
        || (self.window_fetching && (self.pos as u8) & 7 == 6 && scx == 7)
      {
        self.pos = -8;
      } else if self.pos == -9 {
        self.pos = -16;
        return;
      }
    }
    self.window_fetching = false;
    if self.pos < 0 || self.pos >= 160 {
      self.pos += 1;
      return;
    }

    let mut bg_id = bg.id;
    // On CGB, LCDC bit 0 clear keeps the background drawn but takes its
    // priority away: objects go on top whatever their flags say (Pan Docs
    // LCDC). On DMG the background is blanked instead.
    let bg_priority = !(cgb && !lcdc.contains(Lcdc::BG_ON));
    if !lcdc.contains(Lcdc::BG_ON) && !cgb {
      bg_id = 0;
    }
    let draw_obj = obj.filter(|o| o.id != 0 && lcdc.contains(Lcdc::SPRITES_ON));
    let draw_obj = draw_obj
      .filter(|o| !(bg_priority && bg_id != 0 && (bg.prio || o.behind)));
    self
      .pending
      .push(Packed::new(self.lcd_x, bg, bg_id, draw_obj));
    self.pos += 1;
    self.lcd_x += 1;
  }

  /// Whether popped pixels still wait for colour.
  pub(super) fn colouring(&self) -> bool {
    !self.pending.is_empty()
  }

  /// Age the popped pixels a dot, and colour those old enough.
  fn colour_pending(&mut self, cgb: bool, line: &mut [u16], mem: &Memory) {
    // Fitted to Mealybug's m3_bgp_change: the LCD colours a pixel six dots
    // after the FIFO pops it, so a palette write reaches pixels already
    // popped.
    if let Some(p) = self.pending.tick() {
      self.colour(p, cgb, line, mem);
    }
  }

  fn colour(&self, p: Packed, cgb: bool, line: &mut [u16], mem: &Memory) {
    let color = if p.0 & Packed::OBJ != 0 {
      let (pal, id) = (p.field(19, 3), p.field(17, 2));
      if cgb {
        mem.obj_palette_color(pal, id)
      } else {
        let pal = mem.palette(if pal != 0 { reg::OBP1 } else { reg::OBP0 });
        DMG_GRAY[usize::from((pal >> (id * 2)) & 3)]
      }
    } else {
      let bg_id = p.field(14, 2);
      if cgb {
        mem.bg_palette_color(p.field(10, 3), bg_id)
      } else {
        DMG_GRAY[usize::from((mem.palette(reg::BGP) >> (bg_id * 2)) & 3)]
      }
    };
    if let Some(px) = line.get_mut(usize::from(p.field(0, 8))) {
      *px = color;
    }
  }

  /// Advance the background/window fetcher by one dot.
  // Inlined into the dot loop it is faster on wasm and slower natively
  // (measured; see docs/benchmarking.md).
  #[cfg_attr(not(target_arch = "wasm32"), inline(never))]
  fn advance_fetcher(&mut self, r: Regs, ly: u8, window_y: u8, mem: &Memory) {
    let (lcdc, cgb) = (r.lcdc, r.cgb);
    match self.fetch {
      0 => {
        if !lcdc.contains(Lcdc::WINDOW_ON) {
          self.wx_triggered = false;
          self.window = false;
        }
        let map = if self.window {
          if lcdc.contains(Lcdc::WINDOW_MAP) {
            0x1C00
          } else {
            0x1800
          }
        } else if lcdc.contains(Lcdc::BG_MAP) {
          0x1C00
        } else {
          0x1800
        };
        let y = self.fetcher_y(r, ly, window_y);
        let x = if self.window {
          self.window_tile_x
        } else if (-16..=-9).contains(&self.pos) {
          r.scx >> 3
        } else {
          let scx = i16::from(r.scx);
          let adjust = i16::from(cgb && !self.during_obj_fetch);
          (((scx + self.pos + 8 - adjust) / 8) & 0x1F) as u8
        };
        self.map_addr = map + usize::from(x) + usize::from(y / 8) * 32;
        self.fetch += 1;
      }
      1 => {
        self.tile = mem.vram_at(0, self.map_addr);
        self.attr = if cgb {
          mem.vram_at(1, self.map_addr)
        } else {
          0
        };
        self.fetch += 1;
      }
      2 | 4 => self.fetch += 1,
      3 => {
        self.lo = mem_tile_byte(
          self.tile,
          self.attr,
          self.fetcher_y(r, ly, window_y),
          0,
          lcdc,
          mem,
        );
        self.fetch += 1;
      }
      _ => {
        if self.fetch == HIGH_T2 {
          self.hi = mem_tile_byte(
            self.tile,
            self.attr,
            self.fetcher_y(r, ly, window_y),
            1,
            lcdc,
            mem,
          );
          if self.window {
            self.window_tile_x = (self.window_tile_x + 1) & 0x1F;
          }
        }
        self.fetch = PUSH;
        if self.bg_len > 0 {
          return;
        }
        let flip = self.attr & 0x20 != 0;
        for i in 0..8u8 {
          let bit = if flip { i } else { 7 - i };
          let id = ((self.hi >> bit) & 1) << 1 | ((self.lo >> bit) & 1);
          self.bg[usize::from(i)] = BgPx {
            id,
            pal: self.attr & 7,
            prio: self.attr & 0x80 != 0,
          };
        }
        self.bg_head = 0;
        self.bg_len = 8;
        self.fetch = TILE_T1;
      }
    }
  }

  /// The row the fetcher reads: the window's line counter, or LY + SCY.
  fn fetcher_y(&self, r: Regs, ly: u8, window_y: u8) -> u8 {
    if self.window {
      window_y
    } else {
      ly.wrapping_add(r.scy)
    }
  }
}

/// A tile's bit-plane byte (`plane` 0 or 1) for row `y`, with the CGB
/// attribute's bank and Y flip.
fn mem_tile_byte(
  tile: u8,
  attr: u8,
  y: u8,
  plane: usize,
  lcdc: Lcdc,
  mem: &Memory,
) -> u8 {
  let base = if lcdc.contains(Lcdc::TILE_DATA) {
    usize::from(tile) * 16
  } else {
    (0x1000 + i32::from(tile as i8) * 16) as usize
  };
  let row = if attr & 0x40 != 0 { 7 - (y & 7) } else { y & 7 };
  mem.vram_at((attr >> 3) & 1, base + usize::from(row) * 2 + plane)
}
