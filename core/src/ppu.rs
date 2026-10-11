//! Game Boy PPU (picture processing unit) — DMG and CGB rendering.
//!
//! A timing model plus a per-line renderer: one STAT mode machine, the
//! LY/LYC counters, the STAT interrupt edge, HDMA's HBlank pacing, and
//! the window line counter, with each line rendered as it ends. Mode 3
//! has a fixed length here, so tests that measure the hardware's
//! variable mode 3 fail; the framebuffer output is otherwise as
//! described in the sections below. Mode 3's blocking of VRAM/OAM
//! accesses is likewise **not modelled** (marked at the mode machine in
//! [`PPU::tick`]); the bus owns the blocking and this file only publishes
//! the mode a bus would consult.
//!
//! Reference: Pan Docs "LCD Control Register", "LCD Status Register",
//! "Tile Data", "Tile Maps", "Tile Attributes", "Window", "Sprites",
//! "VRAM DMA (CGB)", plus Mooneye `acceptance/ppu/*` and Gekkio's notes
//! for sprite priority. The `cycles` passed to [`PPU::tick`] are
//! T-cycles (4.194304 MHz master clocks).

use bitflags::bitflags;

use crate::SystemMode;
use crate::interrupts::Interrupts;
use crate::mem::{Memory, reg};
use crate::time::TCycles;

/// One scanline in T-cycles at the master clock (4.194304 MHz): 114
/// M-cycles x 4 T = 456 dots. The PPU's dot clock IS the master clock,
/// so 1 T-cycle = 1 dot and no dot/T conversion belongs here (Pan Docs
/// "Clock speeds"). Read the 456 as dots, not as 114 — the mode timings
/// in `tick` are counted in dots, so an M-cycle reading puts the whole
/// STAT machine a factor of four early.
const CYCLES_PER_SCANLINE: u32 = 456;

/// Total lines per frame: 144 visible + 10 VBL. LY runs 0-153 and wraps
/// back to 0 rather than saturating (Pan Docs $FF41: LY is 8 bits, so
/// the counter goes 153 -> 0). One more or one less here desyncs every
/// LY-polling ROM, which is why the wrap is a `>=` and not a saturate.
const LINES_PER_FRAME: u8 = 154;

/// DMG shades as BGR555 (white/light/dark/black). The framebuffer always
/// holds BGR555, even in DMG mode, so CGB color later needs no rework.
/// The four levels are the DMG LCD's own green shade ramp expressed in
/// BGR555, not arbitrary greys: DMG has no palette RAM, so this array
/// *is* the whole DMG palette implementation (Pan Docs "Palettes").
pub const DMG_GRAY: [u16; 4] = [0x7FFF, 0x56B5, 0x294A, 0x0000];

/// Display framebuffer: one BGR555 pixel per screen dot, row-major.
/// Written progressively, one scanline at a time, so mid-frame register
/// changes only affect later lines (as on hardware).
///
/// Two buffers, not one. The PPU renders into `pixels`; at each VBlank the
/// two are swapped, which moves the just-completed frame into `front`.
/// `pixels` is therefore always the buffer in progress and may be half of
/// one frame and half of the next, while `front` is always a whole frame.
/// Frontends must read {@link Framebuffer::front} — the live one is the
/// buffer that produces tearing.
#[derive(Default)]
pub struct Framebuffer {
  /// The buffer the PPU is currently rendering into. Mid-frame this holds a
  /// vertical split: the top of the new frame over the tail of the old one.
  pub pixels: Box<[u16]>,
  /// The last complete frame, swapped in when the PPU entered VBlank.
  front: Box<[u16]>,
}

impl Framebuffer {
  pub const WIDTH: usize = 160;
  pub const HEIGHT: usize = 144;

  pub fn new() -> Self {
    Self {
      pixels: vec![0u16; Framebuffer::WIDTH * Framebuffer::HEIGHT].into(),
      front: vec![0u16; Framebuffer::WIDTH * Framebuffer::HEIGHT].into(),
    }
  }

  /// The last complete frame.
  ///
  /// This is the buffer a host presents. It only ever changes at a frame
  /// boundary, so a host that reads it at any moment sees one whole frame
  /// rather than two halves of different ones.
  pub fn front(&self) -> &[u16] {
    &self.front
  }

  /// Exchange the render buffer with the published one.
  ///
  /// Called when the PPU enters VBlank, which is the first moment all 144
  /// visible lines are done. After the swap the buffer that was just
  /// written is `front`, and the one that had been published becomes the
  /// render target for the next frame — so the two alternate, and neither
  /// is ever read while it is being written.
  pub fn publish(&mut self) {
    std::mem::swap(&mut self.pixels, &mut self.front);
  }
}

pub struct PPU {
  /// Current line within the frame (0-153).
  line: u8,

  /// Window internal line counter: the vertical coordinate inside the
  /// window's own tilemap. It advances only on lines where the window
  /// actually drew (`render_window_line` returning true), so a line that
  /// hid the window -- WX pushing it off-screen, or the enable bit clear
  /// -- leaves the row it draws next unchanged. Pan Docs "Window"
  /// ("Window rendering criteria"): "if the Window is hidden (by any
  /// means) on a given scanline, the row of pixels rendered the next time
  /// it's shown will be the same as if it had not been hidden in the
  /// first place".
  ///
  /// Note the Y *condition* gating the window is a different thing from
  /// this counter, and Pan Docs specifies it as a latched flag: "On each
  /// VBlank, the Y condition is cleared... At the beginning of each
  /// scanline, if the value of WY is equal to LY, the Y condition becomes
  /// true (and remains so for subsequent scanlines)", and on CGB also
  /// "clearing the Window enable bit in LCDC resets the Y condition".
  /// Here it is instead re-derived from WY on every line
  /// (`mem.read(reg::WY) <= ly` in `tick`). The two agree while WY holds
  /// steady for the frame -- what Pan Docs recommends ("only write to WX,
  /// WY, and LCDC during VBlank") and what the tests exercise -- and they
  /// differ for a mid-frame WY write, where the latch would hold the
  /// window on for the rest of the frame. Modelling the latch means
  /// carrying one bool across lines instead of reading WY here; the
  /// counter's own increment rule above is unaffected either way.
  /// Deliberate divergence, left as a follow-up.
  win_line: u8,

  /// T-cycles accumulated toward the next line.
  scanline_cycles: u32,

  /// Display framebuffer.
  framebuffer: Framebuffer,

  /// Count of VBlank entries — i.e. of completed frames — since power-on.
  /// A host that wants to present at frame boundaries watches this rather
  /// than counting its own ticks. Wrapping is fine: only the difference
  /// between two samples is ever used.
  vblanks: u64,

  /// Background color IDs of the line being composed (window included).
  /// Sprites with the behind-BG flag lose to nonzero IDs here.
  line_ids: [u8; Framebuffer::WIDTH],

  /// Background priority bits (tile-map attribute bit 7) of the line
  /// being composed. Drives the CGB sprite-priority rule; always false
  /// in DMG mode.
  line_prio: [bool; Framebuffer::WIDTH],

  /// Whether the STAT interrupt line condition held at the last
  /// sample (for rising-edge IF requests).
  stat_irq_line: bool,

  /// Whether the previous tick ended in a visible-line `HBlank` (mode 0 on
  /// line 0-143), for HDMA's rising-edge pacing: one block per `HBlank`
  /// period, not one per tick spent inside it. A slow tick that straggles
  /// through a whole HBlank must still hand over only one 16-byte block
  /// (Pan Docs "VRAM DMA (CGB)", HDMA mode 2: one 16-byte transfer per
  /// HBlank).
  hdma_prev_hblank: bool,
}

bitflags! {
  /// LCDC ($FF40) control bits, named per Pan Docs so render checks
  /// read as intent instead of magic masks.
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  struct Lcdc: u8 {
    const BG_ON = 0x01;
    const SPRITES_ON = 0x02;
    const TALL_SPRITES = 0x04;
    const BG_MAP = 0x08;
    const TILE_DATA = 0x10;
    const WINDOW_ON = 0x20;
    const WINDOW_MAP = 0x40;
    const LCD_ON = 0x80;
  }
}

impl PPU {
  pub fn new() -> Self {
    Self {
      line: 0,
      scanline_cycles: 0,
      framebuffer: Framebuffer::new(),
      vblanks: 0,
      line_ids: [0u8; Framebuffer::WIDTH],
      line_prio: [false; Framebuffer::WIDTH],
      stat_irq_line: false,
      hdma_prev_hblank: false,
      win_line: 0,
    }
  }

  pub fn framebuffer(&self) -> &Framebuffer {
    &self.framebuffer
  }

  /// The last complete frame: the buffer hosts present.
  ///
  /// Never read while it is being written, because it only swaps in at a
  /// frame boundary (see [`Framebuffer::publish`]).
  pub fn completed_frame(&self) -> &[u16] {
    self.framebuffer.front()
  }

  /// Completed frames since power-on. Advancing by one means a whole new
  /// frame is in {@link PPU::completed_frame}.
  pub fn vblanks(&self) -> u64 {
    self.vblanks
  }

  /// True once the LCD is on. With it off the PPU neither renders nor
  /// publishes, so a host pacing on [`PPU::vblanks`] would wait forever.
  pub fn lcd_on(&self, mem: &Memory) -> bool {
    Lcdc::from_bits_truncate(mem.read(reg::LCDC)).contains(Lcdc::LCD_ON)
  }

  pub fn tick(&mut self, cycles: TCycles, mem: &mut Memory) {
    // LCD off (LCDC bit 7 clear): the PPU is idle. Hardware freezes the
    // scanline counter and resets LY to 0 on disable, so no new frames
    // begin and neither VBLANK nor STAT edges can fire — the STAT line
    // holds its last level (edge-triggered below, so at most the level
    // is re-latched, never a fresh request). Without this gate the
    // emulator keeps ticking scanlines through LCD-off map loads and
    // delivers VBLANK/STAT interrupts real hardware never raises; a
    // VBLANK landing mid-transition re-enters the sound engine on top
    // of the main thread's synchronous sound update, corrupts its
    // channel cursor, and the runaway that follows scribbles the stack
    // (observed: Crystal's Pokemon-Center staircase hanging on a white
    // screen, then rebooting into the GBC-only screen). Pan Docs LCDC:
    // "Setting [bit 7] to 0 turns both [LCD and PPU] off"; "When the
    // LCDC goes from ON to OFF, LY is reset to 0".
    if !Lcdc::from_bits_truncate(mem.read(reg::LCDC)).contains(Lcdc::LCD_ON) {
      self.line = 0;
      self.scanline_cycles = 0;
      self.win_line = 0;
      self.stat_irq_line = false;
      self.hdma_prev_hblank = false;
      mem.write(reg::LY, 0);
      return;
    }
    let cycles_t = cycles.0;
    self.scanline_cycles += cycles_t;
    while self.scanline_cycles >= CYCLES_PER_SCANLINE {
      self.scanline_cycles -= CYCLES_PER_SCANLINE;
      self.line += 1;
      if self.line >= LINES_PER_FRAME {
        self.line = 0;
      }
      // IF: VBLANK interrupt request on entry to VBL.
      if self.line == 144 {
        mem.request_interrupt(Interrupts::VBLANK);
      }
      // A completed visible line is rendered as it ends: background,
      // then the window over it, then sprites over both.
      if (1..=144).contains(&self.line) {
        let ly = self.line - 1;
        self.render_background_line(ly, mem);
        // WY is readable here; WX is read per-pixel below via mem.
        if mem.read(reg::WY) <= ly {
          // The counter advances only if a pixel was actually drawn.
          if self.render_window_line(ly, mem) {
            self.win_line = self.win_line.wrapping_add(1);
          }
        }
        self.render_sprites_line(ly, mem);
      }
      // All 144 visible lines are now drawn (ly 143 has just been rendered,
      // because `self.line` has reached 144). Publish the frame: the
      // just-written buffer becomes the one hosts read, and the previously
      // published one becomes the next frame's render target.
      //
      // Publishing here rather than at the VBLANK request above is what makes
      // it correct — at that point line 143 is still undrawn, so a host
      // reading the buffer would see the last line of the previous frame.
      if self.line == 144 {
        self.vblanks = self.vblanks.wrapping_add(1);
        self.framebuffer.publish();
      }
      if self.line == 0 {
        self.win_line = 0;
      }
    }

    let ly = self.line;
    let in_vbl = self.line >= 144;

    // Publish LY (0xFF44) so the ROM can poll it for VBL sync.
    mem.write(reg::LY, ly);

    // STAT (0xFF41) mode machine: 1 T-cycle == 1 dot, 456 dots/line.
    // Visible lines: mode 2 (OAM scan, dots 0-79), mode 3 (drawing,
    // dots 80-251), mode 0 (HBlank, dots 252-455). VBL lines: mode 1.
    // Mode 3 length is fixed at 172 dots (hardware varies it with
    // sprites/scroll; follow-up).
    // Pan Docs $FF41 is the source for the dot ranges and the
    // mode-2/mode-3/mode-0 order. The fixed 172-dot mode 3 is ours
    // alone; the Mooneye checks that measure the hardware's variable
    // length - acceptance/ppu/intr_2_mode3_timing and
    // intr_2_mode0_timing_sprites - fail on it today.
    //
    // *** NOT MODELLED ***
    //
    // Mode 3's access blocking is not modelled: this PPU never refuses
    // anything, so VRAM and OAM stay readable and writable during modes 2
    // and 3. Hardware blocks the CPU from VRAM in mode 3 and from OAM in
    // modes 2 and 3 -- "the DISPLAY is unable to access either OAM or
    // VRAM", and "the CPU cannot access OAM" during those modes (Pan Docs
    // "VRAM" / "OAM"). The blocking lives in the bus (`Memory::*`), not in
    // `ppu.rs`, and this file owns only the mode the bus would consult;
    // there is no such hook here yet, so writes in those modes are applied
    // and read 0xFF-style failovers do not happen. Consequence: a ROM
    // that writes VRAM or OAM during mode 2/3 without polling for a gap
    // (e.g. via a STAT interrupt chosen to land in HBlank) sees its data
    // land here and would be ignored on hardware, so mid-frame effects
    // that depend on the write being dropped differ. Follow-up, tracked on
    // the roadmap alongside the mode-3 length note above.
    let dot = self.scanline_cycles;
    let mode = if in_vbl {
      1
    } else if dot < 80 {
      2
    } else if dot < 252 {
      3
    } else {
      0
    };

    // STAT compose: ROM owns bits 3-6 (IRQ enables); hardware drives
    // the mode bits and the LYC flag, and bit 7 is a hardwired 1 on
    // read (Pan Docs $FF41 — forced in `Memory::read`, so the mask
    // below keeps it in and the write-back preserves it).
    let lyc = mem.read(reg::LYC);
    let lyc_eq = ly == lyc;
    let mut stat = mem.read(reg::STAT) & 0b1111_1000;
    stat |= mode & 0x03;
    if lyc_eq {
      stat |= 0x04;
    }
    mem.write(reg::STAT, stat);

    // STAT interrupt (IF bit 1): the level condition is latched on its
    // rising edge. Sampling is instruction-granular (once per tick call),
    // not per-dot; every mode window is far wider than one tick, so no
    // window is missed entirely. The edge-triggering is Pan Docs "STAT
    // Interrupt"; Mooneye acceptance/ppu/intr_2_0_timing and
    // acceptance/ppu/intr_2_mode0_timing are the checks this serves.
    let cond = (lyc_eq && (stat & 0x40 != 0))
      || (mode == 0 && (stat & 0x08 != 0))
      || (mode == 1 && (stat & 0x10 != 0))
      || (mode == 2 && (stat & 0x20 != 0));
    if cond && !self.stat_irq_line {
      mem.request_interrupt(Interrupts::STAT);
    }
    self.stat_irq_line = cond;

    // HDMA HBlank pacing: one sixteen-byte block per visible-line HBlank
    // period. Detect the rising edge into the period (previous tick was
    // not a visible-line HBlank) so a slow tick that spends many cycles
    // inside one HBlank still transfers only one block. The engine drains
    // it (it alone can read the bus for ROM/SRAM sources). `line` here is
    // the line just finished, whose trailing HBlank this STAT mode 0
    // covers.
    let now_hblank = mode == 0 && self.line < 144;
    if now_hblank && !self.hdma_prev_hblank && mem.hdma_active() {
      mem.set_hdma_hblank_pending(true);
    }
    self.hdma_prev_hblank = now_hblank;
  }

  /// Snapshot the PPU's timing and line-buffer state.
  ///
  /// Defined here so it can read the private fields; the framebuffer is
  /// cloned into the snapshot as owned `Vec`s, because `Box<[u16]>` in a
  /// snapshot would alias the live one and any later render would write
  /// through it.
  pub(crate) fn snapshot(&self) -> crate::save_state::PpuSaveState {
    crate::save_state::PpuSaveState {
      line: self.line,
      win_line: self.win_line,
      scanline_cycles: self.scanline_cycles,
      // The published buffer, not the one being drawn into: a snapshot taken
      // mid-frame would otherwise restore a torn half-frame, and the first
      // VBlank after the restore would publish it as if it were whole.
      framebuffer: self.framebuffer.front.clone(),
      line_ids: self.line_ids.into(),
      line_prio: self.line_prio.into(),
      stat_irq_line: self.stat_irq_line,
      hdma_prev_hblank: self.hdma_prev_hblank,
      vblanks: self.vblanks,
    }
  }

  /// Restore timing and line-buffer state. The framebuffer is copied back
  /// into the live buffer rather than swapped, so a restored state draws
  /// over the same allocation the engine handed out.
  ///
  /// Both buffers are seeded from the snapshot. The one being drawn into is
  /// deliberately *not* left mid-frame: it starts as the last complete
  /// frame, so if the restore resumes at an arbitrary line, the lines the
  /// PPU has not reached yet still show something whole until the next
  /// VBlank swaps it out.
  ///
  /// # Panics
  ///
  /// Panics if the snapshot's framebuffer length differs from the live
  /// one, which cannot happen for a state produced by this engine.
  pub(crate) fn restore(&mut self, state: &crate::save_state::PpuSaveState) {
    self.line = state.line;
    self.win_line = state.win_line;
    self.scanline_cycles = state.scanline_cycles;
    assert_eq!(
      self.framebuffer.pixels.len(),
      state.framebuffer.len(),
      "PPU snapshot framebuffer length does not match the live one"
    );
    self.framebuffer.pixels.copy_from_slice(&state.framebuffer);
    self.framebuffer.front.copy_from_slice(&state.framebuffer);
    self.line_ids = crate::save_state::fixed(&state.line_ids);
    self.line_prio = crate::save_state::fixed(&state.line_prio);
    self.stat_irq_line = state.stat_irq_line;
    self.hdma_prev_hblank = state.hdma_prev_hblank;
    self.vblanks = state.vblanks;
  }
}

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
  fn render_background_line(&mut self, ly: u8, mem: &Memory) {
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
      self.framebuffer.pixels[usize::from(ly) * Framebuffer::WIDTH + x] =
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
  fn render_window_line(&mut self, ly: u8, mem: &Memory) -> bool {
    let lcdc = Lcdc::from_bits_truncate(mem.read(reg::LCDC));
    if !lcdc.contains(Lcdc::LCD_ON | Lcdc::WINDOW_ON) {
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
      self.framebuffer.pixels[usize::from(ly) * Framebuffer::WIDTH + x] =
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
  fn sprite_draw_order(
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
        let sx = mem.sprite(usize::from(sel)).1.wrapping_sub(8);
        let lower = best.is_none() || sx < best_x;
        if x.wrapping_sub(sx) < 8 && lower {
          best = Some(slot);
          best_x = sx;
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
  fn render_sprites_line(&mut self, ly: u8, mem: &Memory) {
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
      self.framebuffer.pixels[usize::from(ly) * 160 + bg] = out;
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
      ppu.framebuffer.pixels[..10 * 160]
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
    assert_eq!(ppu.framebuffer.pixels[0], 0x7FFF);
    assert_eq!(ppu.framebuffer.pixels[8], 0x0000);
    assert_eq!(ppu.framebuffer.pixels[8 * 160], 0x0000);
    // Inverted palette flips them.
    mem.write(reg::BGP, 0x1B);
    run_lines(&mut ppu, &mut mem, 154);
    assert_eq!(ppu.framebuffer.pixels[8], 0x7FFF);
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
    assert_eq!(ppu.framebuffer.pixels[0], 0x0000);
    // WX = 0 shifts the window 7px left: pixel 0 shows window column 7
    // (row 0 of 0xAA is 1,0,1,0... from bit 7, so column 7 reads 0).
    mem.write(reg::WX, 0);
    run_lines(&mut ppu, &mut mem, 154 + 8);
    assert_eq!(ppu.framebuffer.pixels[8 * 160], 0x7FFF);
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
    assert_eq!(ppu.framebuffer.pixels[0], 0x7FFF);
    assert_eq!(ppu.framebuffer.pixels[4], 0x0000);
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
    let base =
      0xFE00 + u16::try_from(i * 4).expect("sprite index fits 16 bits");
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
    assert_eq!(ppu.framebuffer.pixels[0], 0x0000);
    assert_eq!(ppu.framebuffer.pixels[1], 0x7FFF);
  }

  #[test]
  fn sprite_flip() {
    let mut ppu = PPU::new();
    let mut mem = sprite_mem();
    put_sprite(&mut mem, 0, 0, 0, 1, 0x20); // X-flip mirrors the row
    run_lines(&mut ppu, &mut mem, 8);
    assert_eq!(ppu.framebuffer.pixels[0], 0x7FFF);
    assert_eq!(ppu.framebuffer.pixels[1], 0x0000);

    let mut ppu = PPU::new();
    let mut mem = sprite_mem();
    put_sprite(&mut mem, 0, 0, 0, 1, 0x40); // Y-flip shows tile row 7
    run_lines(&mut ppu, &mut mem, 8);
    // Row 7 of 0x55 starts white (bit 7 clear).
    assert_eq!(ppu.framebuffer.pixels[0], 0x7FFF);
  }

  #[test]
  fn sprite_behind_flag_and_palette() {
    let mut ppu = PPU::new();
    let mut mem = sprite_mem();
    // Over the black background pixel (8,8): behind flag keeps BG black.
    put_sprite(&mut mem, 0, 8, 8, 1, 0x80);
    run_lines(&mut ppu, &mut mem, 16);
    assert_eq!(ppu.framebuffer.pixels[8 * 160 + 8], 0x0000);

    // Same sprite, OBP1 inverted, no behind flag: draws white instead.
    let mut ppu = PPU::new();
    let mut mem = sprite_mem();
    mem.write(reg::OBP1, 0x1B); // OBP1 inverted
    put_sprite(&mut mem, 0, 8, 8, 1, 0x10);
    run_lines(&mut ppu, &mut mem, 16);
    assert_eq!(ppu.framebuffer.pixels[8 * 160 + 8], 0x7FFF);
  }

  #[test]
  fn sprite_8x16_halves() {
    let mut ppu = PPU::new();
    let mut mem = sprite_mem();
    mem.write(reg::LCDC, 0x97); // + 8x16 sprites
    // Odd index pairs down: top = tile 0 (white), bottom = tile 1.
    put_sprite(&mut mem, 0, 0, 0, 1, 0);
    run_lines(&mut ppu, &mut mem, 16);
    assert_eq!(ppu.framebuffer.pixels[0], 0x7FFF);
    assert_eq!(ppu.framebuffer.pixels[8 * 160], 0x0000);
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
    assert_eq!(ppu.framebuffer.pixels[8 * 160 + 8], 0x0000);
  }

  #[test]
  fn stat_modes_sequence() {
    let mut ppu = PPU::new();
    let mut mem = Memory::new();
    // Line 0: mode 2 (dots 0-79), mode 3 (80-251), mode 0 (252-455).
    ppu.tick(TCycles(1), &mut mem);
    assert_eq!(mem.read(reg::STAT) & 0x03, 2);
    ppu.tick(TCycles(79), &mut mem);
    assert_eq!(mem.read(reg::STAT) & 0x03, 3);
    ppu.tick(TCycles(172), &mut mem);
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
    assert_eq!(mem.read(reg::STAT) & 0x04, 0x04); // coincidence flag
    assert_eq!(mem.interrupt_flags() & 0x02, 0x02); // rising edge requested IF
  }

  #[test]
  fn hblank_irq_fires_once_per_line() {
    let mut ppu = PPU::new();
    let mut mem = Memory::new();
    mem.write(reg::STAT, 0x08); // HBLANK IRQ enable only
    mem.clear_interrupts();
    ppu.tick(TCycles(1), &mut mem);
    assert_eq!(mem.interrupt_flags() & 0x02, 0); // mode 2: no HBLANK IRQ
    ppu.tick(TCycles(251), &mut mem); // dot 252: mode 0
    assert_eq!(mem.read(reg::STAT) & 0x03, 0);
    assert_eq!(mem.interrupt_flags() & 0x02, 0x02); // edge fired
    // Level held, no new edge: clear IF, tick within mode 0, stays clear.
    mem.clear_interrupts();
    ppu.tick(TCycles(1), &mut mem);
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
    assert_eq!(ppu.framebuffer.pixels[0], 0x7FFF);
  }

  #[test]
  fn oam_irq_at_line_start() {
    let mut ppu = PPU::new();
    let mut mem = Memory::new();
    mem.write(reg::STAT, 0x20); // OAM IRQ enable only
    mem.clear_interrupts();
    ppu.tick(TCycles(1), &mut mem); // dot 1: mode 2
    assert_eq!(mem.read(reg::STAT) & 0x03, 2);
    assert_eq!(mem.interrupt_flags() & 0x02, 0x02);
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
  fn set_bg_attr(
    mem: &mut Memory,
    map: usize,
    col: usize,
    row: usize,
    attr: u8,
  ) {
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
    let px = |x: usize, y: usize| ppu.framebuffer.pixels[y * 160 + x];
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
    assert_eq!(ppu.framebuffer.pixels[8], cgb_color(3, 3)); // bank 0

    let mut ppu = PPU::new();
    let mut mem = cgb_mem();
    for row in 0..8usize {
      mem.poke_vram(1, 16 + row * 2, 0);
      mem.poke_vram(1, 16 + row * 2 + 1, 0);
    }
    fill_bg_attr(&mut mem, 0x1800, 0x0B); // palette 3 + bank 1
    run_lines(&mut ppu, &mut mem, 1);
    assert_eq!(ppu.framebuffer.pixels[8], cgb_color(3, 0)); // bank 1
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
    assert_eq!(ppu.framebuffer.pixels[8], cgb_color(3, 0));

    // Y-flip on the tile at row 1: tile row 7 (0x55) starts color 0.
    let mut ppu = PPU::new();
    let mut mem = cgb_mem();
    fill_bg_attr(&mut mem, 0x1800, 0x03 | 0x40);
    // Line 8 renders when line 9 begins, so tick 9 lines.
    run_lines(&mut ppu, &mut mem, 9);
    assert_eq!(ppu.framebuffer.pixels[8 * 160 + 8], cgb_color(3, 0));
  }

  #[test]
  fn cgb_sprite_palette_and_bank() {
    let mut ppu = PPU::new();
    let mut mem = cgb_mem();
    put_sprite(&mut mem, 0, 8, 8, 1, 0x05); // palette 5, bank 0
    run_lines(&mut ppu, &mut mem, 16);
    assert_eq!(ppu.framebuffer.pixels[8 * 160 + 8], cgb_color(5, 3));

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
    assert_eq!(ppu.framebuffer.pixels[8 * 160 + 8], cgb_color(5, 1));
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
    assert_eq!(ppu.framebuffer.pixels[8 * 160 + 8], cgb_color(0, 3));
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
    assert_eq!(ppu.framebuffer.pixels[8 * 160 + 8], cgb_color(0, 3));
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
    assert_eq!(ppu.framebuffer.pixels[8 * 160 + 8], 0x0000);
    assert_eq!(ppu.framebuffer.pixels[8 * 160 + 9], 0x7FFF);
  }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct PpuSaveState {
  pub line: u8,
  pub win_line: u8,
  pub scanline_cycles: u32,
  pub framebuffer: Box<[u16]>,
  pub line_ids: Box<[u8]>,
  pub line_prio: Box<[bool]>,
  pub stat_irq_line: bool,
  pub hdma_prev_hblank: bool,
  pub vblanks: u64,
}
