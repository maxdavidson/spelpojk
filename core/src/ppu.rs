//! Game Boy PPU (picture processing unit) — DMG and CGB rendering.
//!
//! A timing model plus a per-line renderer: one STAT mode machine, the
//! LY/LYC counters, the STAT interrupt edge, HDMA's `HBlank` pacing, and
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
use crate::engine::SaveStateError;

use bitflags::bitflags;

use crate::SystemMode;
use crate::interrupts::Interrupts;
use crate::memory::{Memory, PpuLocks, reg};
use crate::time::TCycles;

/// One scanline in T-cycles at the master clock (4.194304 MHz): 114
/// M-cycles x 4 T = 456 dots. The PPU's dot clock IS the master clock,
/// so 1 T-cycle = 1 dot and no dot/T conversion belongs here (Pan Docs
/// "Clock speeds"). Read the 456 as dots, not as 114 — the mode timings
/// in `tick` are counted in dots, so an M-cycle reading puts the whole
/// STAT machine a factor of four early.
mod fifo;
#[cfg(test)]
mod tests;

/// Display framebuffer: one BGR555 pixel per screen dot, row-major.
/// Written progressively, one scanline at a time, so mid-frame register
/// changes only affect later lines (as on hardware).
///
/// Two buffers, not one. The PPU renders into `back`; at each `VBlank` the
/// two are swapped, which moves the just-completed frame into `front`.
/// `back` is therefore always the buffer in progress and may be half of
/// one frame and half of the next, while `front` is always a whole frame.
/// Frontends must read {@link `Framebuffer::front`} — the live one is the
/// buffer that produces tearing.
#[derive(Default)]
pub struct Framebuffer {
  /// The buffer the PPU is currently rendering into. Mid-frame this holds a
  /// vertical split: the top of the new frame over the tail of the old one.
  back: Box<[u16]>,
  /// The last complete frame, swapped in when the PPU entered `VBlank`.
  front: Box<[u16]>,
}

impl Framebuffer {
  pub const WIDTH: usize = 160;
  pub const HEIGHT: usize = 144;

  pub fn new() -> Self {
    Self {
      back: vec![0u16; Framebuffer::WIDTH * Framebuffer::HEIGHT].into(),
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

  /// Exchange the back buffer with the front one.
  ///
  /// Called when the PPU enters `VBlank`, which is the first moment all 144
  /// visible lines are done. After the swap the buffer that was just
  /// written is `front`, and the one that had been published becomes the
  /// render target for the next frame — so the two alternate, and neither
  /// is ever read while it is being written.
  pub fn swap(&mut self) {
    std::mem::swap(&mut self.back, &mut self.front);
  }

  /// Fill both buffers with one colour.
  pub fn fill(&mut self, colour: u16) {
    self.back.fill(colour);
    self.front.fill(colour);
  }
}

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

#[allow(clippy::upper_case_acronyms)] // The name is the hardware's.
pub struct PPU {
  /// Current line within the frame (0-153).
  line: u8,

  /// The window's line counter: the window row it fetches. It counts the
  /// lines the window started on, from $FF at the start of each frame (Pan
  /// Docs "Window": a line that hides the window leaves it alone).
  window_y: u8,
  /// The WY condition: latched once LY has matched WY with the window
  /// enabled, until the next frame (Pan Docs "Window").
  wy_triggered: bool,
  /// Mode 3's pixel pipeline for the current line, from its start.
  mode3: Option<fifo::Mode3>,
  /// The dot mode 3 ended on this line, or `u32::MAX` while it runs.
  m3_end: u32,

  /// T-cycles accumulated toward the next line.
  scanline_cycles: u32,

  /// Display framebuffer.
  framebuffer: Framebuffer,

  /// Count of `VBlank` entries — i.e. of completed frames — since power-on.
  /// A host that wants to present at frame boundaries watches this rather
  /// than counting its own ticks. Wrapping is fine: only the difference
  /// between two samples is ever used.
  vblanks: u64,

  /// Whether the STAT interrupt line condition held at the last
  /// sample (for rising-edge IF requests).
  stat_irq_line: bool,
  /// Set while the LCD is off; cleared once the first line it turns on for has
  /// ended. That line has no OAM scan, so the OAM bug cannot fire on it.
  first_line_after_on: bool,
  /// Whether the picture has been blanked since the LCD last went off.
  blanked: bool,

  /// Whether the previous tick ended in a visible-line `HBlank` (mode 0 on
  /// line 0-143), for HDMA's rising-edge pacing: one block per `HBlank`
  /// period, not one per tick spent inside it. A slow tick that straggles
  /// through a whole `HBlank` must still hand over only one 16-byte block
  /// (Pan Docs "VRAM DMA (CGB)", HDMA mode 2: one 16-byte transfer per
  /// `HBlank`).
  hdma_prev_hblank: bool,

  /// What the last full evaluation of the per-tick outputs saw (see
  /// [`TailCache`]). Derived state: not saved, reset on restore.
  tail: TailCache,
}

/// The inputs of the last full evaluation of a tick's outputs (LY, STAT,
/// the STAT interrupt line, the bus locks, the OAM bug row, HDMA pacing),
/// and the dot until which they stay the same for those inputs.
///
/// Beyond dot 88 the outputs depend on the dot only through comparisons
/// with the line's mode 3 end (`m3_end`, plus the STAT lag, plus 4), so up
/// to the next of those the outputs are a function of the line, `m3_end`,
/// LYC and the STAT byte alone. With those unchanged and no STAT write
/// glitch pending, a tick repeats the outputs already published: the STAT
/// interrupt condition is the latched line level, so no edge can occur.
#[derive(Clone, Copy)]
struct TailCache {
  /// First dot the outputs may differ at; 0 when nothing is cached.
  until: u32,
  line: u8,
  m3_end: u32,
  lyc: u8,
  /// The STAT byte as the evaluation stored it.
  stat: u8,
  /// The LY value it published.
  ly_reg: u8,
}

impl TailCache {
  const NONE: TailCache = TailCache {
    until: 0,
    line: 0,
    m3_end: 0,
    lyc: 0,
    stat: 0,
    ly_reg: 0,
  };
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
      stat_irq_line: false,
      first_line_after_on: false,
      blanked: false,
      hdma_prev_hblank: false,
      window_y: 0xFF,
      wy_triggered: false,
      mode3: None,
      m3_end: u32::MAX,
      tail: TailCache::NONE,
    }
  }

  #[cfg(test)]
  pub fn back_buffer(&self) -> &[u16] {
    &self.framebuffer.back
  }

  /// The last complete frame: the buffer hosts present.
  ///
  /// Never read while it is being written, because it only swaps in at a
  /// frame boundary (see [`Framebuffer::swap`]).
  pub fn completed_frame(&self) -> &[u16] {
    self.framebuffer.front()
  }

  /// Completed frames since power-on. Advancing by one means a whole new
  /// frame is in {@link `PPU::completed_frame`}.
  pub fn vblanks(&self) -> u64 {
    self.vblanks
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
    if !Lcdc::from_bits_truncate(mem.io_reg(reg::LCDC)).contains(Lcdc::LCD_ON) {
      self.line = 0;
      self.scanline_cycles = 4;
      self.window_y = 0xFF;
      self.wy_triggered = false;
      self.mode3 = None;
      self.m3_end = u32::MAX;
      self.hdma_prev_hblank = false;
      self.tail = TailCache::NONE;
      mem.set_ppu_locks(PpuLocks::default());
      mem.set_oam_bug_row(None);
      self.first_line_after_on = true;
      // The screen is white while the LCD is off, so the last picture is
      // blanked once, rather than left on the screen.
      if !self.blanked {
        self.framebuffer.fill(DMG_GRAY[0]);
        self.blanked = true;
      }
      mem.set_io_reg(reg::LY, 0);
      // The mode bits (STAT 1:0) read 0 while the PPU is disabled (Pan Docs
      // STAT: the mode "Reports 0 instead when the PPU is disabled"). Without
      // this they freeze at their last value, and a ROM that polls for mode
      // 0 or 1 (`ldh a,(STAT); and 2; jr nz`) spins forever. SM8300's VRAM
      // routine does exactly that with the LCD off.
      let stat = (mem.io_reg(reg::STAT) | 0x80) & !0b11;
      mem.set_io_reg(reg::STAT, stat);
      // The LY=LYC flag keeps its value while the LCD is off, and so does its
      // part of the STAT interrupt line: turning the LCD on with the flag
      // still set is no rising edge (Mooneye stat_lyc_onoff).
      self.stat_irq_line = stat & 0x44 == 0x44;
      return;
    }
    self.blanked = false;
    let mut left = cycles.0;
    while left > 0 {
      left -= self.dots(left, mem);
    }

    // Taken every tick: the glitch lasts until the PPU's next tick.
    let stat_glitch = mem.take_stat_write_glitch();
    // A tick of under a line cannot leave a line and come back to it, so on
    // the cached line the dot has only moved forward since the evaluation.
    let t = self.tail;
    if !stat_glitch
      && cycles.0 < CYCLES_PER_SCANLINE
      && self.scanline_cycles < t.until
      && self.line == t.line
      && self.m3_end == t.m3_end
      && mem.io_reg(reg::LYC) == t.lyc
      && mem.io_reg(reg::STAT) == t.stat
    {
      mem.set_io_reg(reg::LY, t.ly_reg);
      return;
    }
    self.publish(stat_glitch, mem);
  }

  /// Publish the tick's outputs: LY, STAT and its interrupt, the bus locks,
  /// the OAM bug row and HDMA's `HBlank` pacing. `stat_glitch` is the DMG
  /// STAT write glitch taken for this tick.
  fn publish(&mut self, stat_glitch: bool, mem: &mut Memory) {
    let ly = self.line;
    let in_vbl = self.line >= 144;

    // Publish LY (0xFF44) so the ROM can poll it for VBL sync. Line 153
    // reads 0 after its first M-cycle (the LY=153 quirk).
    let ly_reg = if ly == 153 && self.scanline_cycles >= 4 {
      0
    } else {
      ly
    };
    mem.set_io_reg(reg::LY, ly_reg);

    // STAT (0xFF41) mode machine: 456 dots a line. Visible lines: mode 2
    // (OAM scan, dots 0-79), mode 3 (drawing, from dot 80 until the pixel
    // pipeline is done, see `fifo`), mode 0 (HBlank). VBlank lines: mode 1.
    // The bits software reads lag the internal mode, which raises the STAT
    // interrupt's mode-0 and mode-1 edges. The mode-2 edge is at the line
    // start, and the LYC flag is compared from dot 4.
    let dot = self.scanline_cycles;
    // The STAT mode bits lag the internal mode by a dot on DMG and two on
    // CGB (fitted: Mooneye intr_2_mode0_timing_sprites and the ppu/intr_2
    // set on DMG, Gambatte's sprite tests on CGB).
    let vlag = if mem.cgb() { 2 } else { 1 };
    // The first dots of a line still show the previous line, which is in
    // VBlank on line 0 (the previous line is 153) and on lines 145 to 153.
    let (vis_dot, vis_vbl) = if dot >= vlag {
      (dot - vlag, in_vbl)
    } else {
      (
        dot + CYCLES_PER_SCANLINE - vlag,
        self.line == 0 || self.line > 144,
      )
    };
    // Mode 3 ends when its 160th pixel is out (see `fifo`); until then the
    // line is still in mode 3.
    let end = self.m3_end;
    // The first line after the LCD turns on has no OAM scan: it reads mode 0
    // until mode 3 (Mooneye lcdon_timing).
    let first = self.first_line_after_on;
    let vis_mode = if vis_vbl {
      1
    } else if vis_dot < 80 {
      if first { 0 } else { 2 }
    } else if vis_dot < end {
      3
    } else {
      0
    };
    let lyc = mem.io_reg(reg::LYC);
    // The line LYC is compared with. Line 153 compares as 153, then as no
    // line, then as 0 (SameBoy display.c, the LY=153 quirk). The flag sees
    // the comparison 4 dots after the interrupt does.
    let compared = |d: u32| match (ly, d) {
      (153, 0..4) => Some(153),
      (153, 4..8) => None,
      (153, _) => Some(0),
      _ => Some(ly),
    };
    let lyc_eq = dot >= 4 && compared(dot - 4) == Some(lyc);
    let mut stat = (mem.io_reg(reg::STAT) | 0x80) & 0b1111_1000;
    stat |= vis_mode & 0x03;
    if lyc_eq {
      stat |= 0x04;
    }
    mem.set_io_reg(reg::STAT, stat);

    // STAT interrupt (IF bit 1): the level is latched on its rising edge.
    // The STAT mode-1 source starts 4 dots into line 144, after the VBlank
    // interrupt (Mooneye intr_1_2_timing with line 0's late mode-2 edge).
    let vbl_irq = in_vbl && !(self.line == 144 && dot < 4);
    let raw_mode = if vbl_irq {
      1
    } else if in_vbl {
      0
    } else if dot < 80 {
      2
    } else if dot < end {
      3
    } else {
      0
    };
    let lyc_irq = compared(dot) == Some(lyc);
    // Line 0's mode-2 interrupt comes 4 dots late (SameBoy display.c: the
    // OAM interrupt is early on every line but 0).
    let mode2_start = if self.line == 0 { 4 } else { 0 };
    let mode2_edge =
      (mode2_start..80).contains(&dot) && self.line <= 144 && !first;
    let cond = (lyc_irq && (stat & 0x40 != 0))
      || (mode2_edge && (stat & 0x20 != 0))
      || (raw_mode == 0 && (stat & 0x08 != 0))
      || (raw_mode == 1 && (stat & 0x10 != 0));
    // The DMG STAT write bug: a STAT write sets every source for a moment,
    // so HBlank, VBlank or LY=LYC raise the interrupt whatever their enable
    // bits (SameBoy `GB_CONFLICT_STAT_DMG`).
    let glitch = stat_glitch && (lyc_irq || raw_mode == 0 || raw_mode == 1);
    if (cond || glitch) && !self.stat_irq_line {
      mem.request_interrupt(Interrupts::STAT);
    }
    self.stat_irq_line = cond;
    // The bus locks: OAM in modes 2 and 3, VRAM in mode 3. Reads lock with
    // the internal modes but unlock with the visible mode 0, 4 dots after
    // mode 3. Writes lock with the visible modes, except that OAM writes pass
    // at dot 80, between modes 2 and 3. On the first line after the LCD turns
    // on, everything locks with the visible mode 3, at dot 84. Mooneye
    // lcdon_timing and lcdon_write_timing.
    let visible = !in_vbl;
    let lock_end = end.saturating_add(4);
    let mode3 = visible && (84..lock_end).contains(&dot);
    let scan = visible && !first;
    mem.set_ppu_locks(PpuLocks {
      oam_read: mode3 || (scan && dot < 84),
      oam_write: mode3 || (scan && (4..80).contains(&dot)),
      vram_read: mode3 || (scan && dot == 80),
      vram_write: mode3,
      // Palette RAM is locked for the whole of mode 3, on both reads and writes.
      cram: mode3,
    });
    // The OAM bug corrupts the row mode 2 is scanning: row r in dots 4r..4r+3.
    // Row 0 has no row before it, so nothing is corrupted in dots 0-3.
    let scanning = self.line < 144 && (4..80).contains(&dot) && !first;
    #[allow(clippy::cast_possible_truncation)] // dot < 80
    mem.set_oam_bug_row(scanning.then_some((dot / 4) as u8));

    // HDMA HBlank pacing: one sixteen-byte block per visible-line HBlank
    // period. Detect the rising edge into the period (previous tick was
    // not a visible-line HBlank) so a slow tick that spends many cycles
    // inside one HBlank still transfers only one block. The engine drains
    // it (it alone can read the bus for ROM/SRAM sources). `line` here is
    // the line just finished, whose trailing HBlank this STAT mode 0
    // covers.
    let now_hblank = vis_mode == 0 && self.line < 144;
    if now_hblank && !self.hdma_prev_hblank && mem.hdma_active() {
      mem.set_hdma_hblank_pending(true);
    }
    self.hdma_prev_hblank = now_hblank;

    // From dot 88 every comparison above with a fixed dot is settled; the
    // ones left are with mode 3's end, through `vis_dot < end`, `dot < end`
    // and `lock_end`. Until the next of those the outputs only change with
    // the inputs `TailCache` records.
    let until = if dot < 88 {
      0
    } else {
      [end, end.saturating_add(vlag), lock_end]
        .into_iter()
        .filter(|&b| b > dot)
        .fold(CYCLES_PER_SCANLINE, u32::min)
    };
    self.tail = TailCache {
      until,
      line: ly,
      m3_end: end,
      lyc,
      stat,
      ly_reg,
    };
  }

  /// Run up to `max` (at least 1) dots of the line and return how many ran:
  /// the WY check at the line start, mode 3's pixel pipeline from dot 84,
  /// and the move to the next line.
  ///
  /// Mode 3 runs a dot per call. The dots around it, where the pipeline is
  /// idle, run as one span up to dot 84 or the line end: memory cannot
  /// change within a tick, so each of those dots would repeat the same
  /// idempotent WY check and palette-glitch clear and nothing else.
  fn dots(&mut self, max: u32, mem: &mut Memory) -> u32 {
    let dot = self.scanline_cycles;
    let mut n = (CYCLES_PER_SCANLINE - dot).min(max);
    if self.line < 144 {
      let lcdc = Lcdc::from_bits_truncate(mem.io_reg(reg::LCDC));
      if dot == 0 {
        self.m3_end = u32::MAX;
      }
      // The WY condition latches once LY has matched WY in the frame, with
      // the window enabled (Pan Docs "Window"). A late WY or LCDC write is
      // seen on the same line (SameBoy `wy_check` after the write).
      // On CGB, clearing LCDC bit 5 resets the WY condition (Pan Docs "Window").
      if mem.cgb() && !lcdc.contains(Lcdc::WINDOW_ON) {
        self.wy_triggered = false;
      }
      if lcdc.contains(Lcdc::WINDOW_ON) && mem.io_reg(reg::WY) == self.line {
        self.wy_triggered = true;
      }
      if dot == 84 {
        let (objs, n) = self.line_objects(lcdc, mem);
        self.mode3 = Some(fifo::Mode3::new(&objs[..n], mem));
      }
      let Self {
        mode3,
        framebuffer,
        window_y,
        wy_triggered,
        line,
        m3_end,
        ..
      } = self;
      match mode3 {
        Some(m3) if !m3.done || m3.colouring() => {
          let row = usize::from(*line) * Framebuffer::WIDTH;
          let pixels = &mut framebuffer.back[row..row + Framebuffer::WIDTH];
          n =
            m3.run(n, dot, m3_end, *line, window_y, *wy_triggered, pixels, mem);
        }
        // Idle until mode 3 starts, or (pipeline done) to the line end.
        _ if dot < 84 => n = n.min(84 - dot),
        _ => {}
      }
    }
    mem.clear_palette_glitch();
    self.scanline_cycles += n;
    if self.scanline_cycles < CYCLES_PER_SCANLINE {
      return n;
    }
    self.scanline_cycles = 0;
    self.mode3 = None;
    self.line += 1;
    self.first_line_after_on = false;
    if self.line >= LINES_PER_FRAME {
      self.line = 0;
    }
    // IF: VBLANK interrupt request on entry to VBL. All 144 lines are drawn,
    // so the frame is published: the just-written buffer becomes the one
    // hosts read.
    if self.line == 144 {
      mem.request_interrupt(Interrupts::VBLANK);
      self.vblanks = self.vblanks.wrapping_add(1);
      self.framebuffer.swap();
      // The window's line counter and the WY condition reset for the frame.
      self.window_y = 0xFF;
      self.wy_triggered = false;
    }
    n
  }

  /// The OAM scan's result: up to ten objects on this line, in OAM order.
  /// Returned as a fixed array and its length: no allocation per line.
  fn line_objects(&self, lcdc: Lcdc, mem: &Memory) -> ([u8; 10], usize) {
    let height: u8 = if lcdc.contains(Lcdc::TALL_SPRITES) {
      16
    } else {
      8
    };
    let mut objs = [0u8; 10];
    let mut n = 0;
    for i in 0..40u8 {
      if self
        .line
        .wrapping_sub(mem.sprite(usize::from(i)).0.wrapping_sub(16))
        < height
      {
        objs[n] = i;
        n += 1;
        if n == objs.len() {
          break;
        }
      }
    }
    (objs, n)
  }

  /// Snapshot the PPU's timing and line-buffer state.
  ///
  /// Defined here so it can read the private fields; the framebuffer is
  /// cloned into the snapshot as owned `Vec`s, because `Box<[u16]>` in a
  /// snapshot would alias the live one and any later render would write
  /// through it.
  pub(crate) fn snapshot(&self) -> PpuSaveState {
    PpuSaveState {
      line: self.line,
      window_y: self.window_y,
      wy_triggered: self.wy_triggered,
      mode3: self.mode3.clone(),
      m3_end: self.m3_end,
      scanline_cycles: self.scanline_cycles,
      // Both buffers: the published frame, and the frame being drawn into.
      // A snapshot taken mid-frame needs the lines drawn so far, or the
      // frame published after the restore would show stale lines at the top.
      framebuffer: self.framebuffer.front.clone(),
      back: self.framebuffer.back.clone(),
      stat_irq_line: self.stat_irq_line,
      first_line_after_on: self.first_line_after_on,
      hdma_prev_hblank: self.hdma_prev_hblank,
      vblanks: self.vblanks,
    }
  }

  /// Check a snapshot against this PPU before any of it is applied: the
  /// line counters must be in range, and the buffers must be the sizes this
  /// PPU allocates. Returns [`SaveStateError::Invalid`], whose `field` names
  /// the first field that fails.
  pub(crate) fn check_snapshot(
    &self,
    state: &PpuSaveState,
  ) -> Result<(), SaveStateError> {
    if state.line >= LINES_PER_FRAME {
      return Err(SaveStateError::Invalid { field: "ppu.line" });
    }
    if state.scanline_cycles >= CYCLES_PER_SCANLINE {
      return Err(SaveStateError::Invalid {
        field: "ppu.scanline_cycles",
      });
    }
    if state.framebuffer.len() != self.framebuffer.front.len() {
      return Err(SaveStateError::Invalid {
        field: "ppu.framebuffer",
      });
    }
    if state.back.len() != self.framebuffer.back.len() {
      return Err(SaveStateError::Invalid { field: "ppu.back" });
    }
    Ok(())
  }

  /// Restore timing and line-buffer state. Both framebuffers are copied back
  /// into the live buffers rather than swapped, so a restored state draws
  /// over the same allocations the engine handed out. The frame being drawn
  /// into comes back mid-frame, as it was when the snapshot was taken.
  ///
  /// [`PPU::check_snapshot`] must have passed for `state`.
  pub(crate) fn restore(&mut self, state: &PpuSaveState) {
    self.line = state.line;
    self.window_y = state.window_y;
    self.wy_triggered = state.wy_triggered;
    self.mode3.clone_from(&state.mode3);
    self.m3_end = state.m3_end;
    self.scanline_cycles = state.scanline_cycles;
    // Whatever is on screen, the next time the LCD is off it is blanked.
    self.blanked = false;
    assert_eq!(
      self.framebuffer.back.len(),
      state.back.len(),
      "PPU snapshot framebuffer length does not match the live one"
    );
    self.framebuffer.front.copy_from_slice(&state.framebuffer);
    self.framebuffer.back.copy_from_slice(&state.back);
    self.stat_irq_line = state.stat_irq_line;
    self.first_line_after_on = state.first_line_after_on;
    self.hdma_prev_hblank = state.hdma_prev_hblank;
    self.vblanks = state.vblanks;
    self.tail = TailCache::NONE;
  }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct PpuSaveState {
  line: u8,
  window_y: u8,
  wy_triggered: bool,
  mode3: Option<fifo::Mode3>,
  m3_end: u32,
  scanline_cycles: u32,
  framebuffer: Box<[u16]>,
  back: Box<[u16]>,
  stat_irq_line: bool,
  first_line_after_on: bool,
  hdma_prev_hblank: bool,
  vblanks: u64,
}
