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
mod render;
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
  /// `VBlank`, the Y condition is cleared... At the beginning of each
  /// scanline, if the value of WY is equal to LY, the Y condition becomes
  /// true (and remains so for subsequent scanlines)", and on CGB also
  /// "clearing the Window enable bit in LCDC resets the Y condition".
  /// Here it is instead re-derived from WY on every line
  /// (`mem.read(reg::WY) <= ly` in `tick`). The two agree while WY holds
  /// steady for the frame -- what Pan Docs recommends ("only write to WX,
  /// WY, and LCDC during `VBlank`") and what the tests exercise -- and they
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

  /// Count of `VBlank` entries — i.e. of completed frames — since power-on.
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
  /// Set while the LCD is off; cleared once the first line it turns on for has
  /// ended. That line has no OAM scan, so the OAM bug cannot fire on it.
  first_line_after_on: bool,

  /// Whether the previous tick ended in a visible-line `HBlank` (mode 0 on
  /// line 0-143), for HDMA's rising-edge pacing: one block per `HBlank`
  /// period, not one per tick spent inside it. A slow tick that straggles
  /// through a whole `HBlank` must still hand over only one 16-byte block
  /// (Pan Docs "VRAM DMA (CGB)", HDMA mode 2: one 16-byte transfer per
  /// `HBlank`).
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
      first_line_after_on: false,
      hdma_prev_hblank: false,
      win_line: 0,
    }
  }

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
    if !Lcdc::from_bits_truncate(mem.read(reg::LCDC)).contains(Lcdc::LCD_ON) {
      self.line = 0;
      self.scanline_cycles = 4;
      self.win_line = 0;
      self.hdma_prev_hblank = false;
      mem.set_ppu_locks(PpuLocks::default());
      mem.set_oam_bug_row(None);
      self.first_line_after_on = true;
      mem.write(reg::LY, 0);
      // The mode bits (STAT 1:0) read 0 while the PPU is disabled (Pan Docs
      // STAT: the mode "Reports 0 instead when the PPU is disabled"). Without
      // this they freeze at their last value, and a ROM that polls for mode
      // 0 or 1 (`ldh a,(STAT); and 2; jr nz`) spins forever. SM8300's VRAM
      // routine does exactly that with the LCD off.
      let stat = mem.read(reg::STAT) & !0b11;
      mem.write(reg::STAT, stat);
      // The LY=LYC flag keeps its value while the LCD is off, and so does its
      // part of the STAT interrupt line: turning the LCD on with the flag
      // still set is no rising edge (Mooneye stat_lyc_onoff).
      self.stat_irq_line = stat & 0x44 == 0x44;
      return;
    }
    let cycles_t = cycles.0;
    self.scanline_cycles += cycles_t;
    while self.scanline_cycles >= CYCLES_PER_SCANLINE {
      self.scanline_cycles -= CYCLES_PER_SCANLINE;
      self.line += 1;
      self.first_line_after_on = false;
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
        self.framebuffer.swap();
      }
      if self.line == 0 {
        self.win_line = 0;
      }
    }

    let ly = self.line;
    let in_vbl = self.line >= 144;

    // Publish LY (0xFF44) so the ROM can poll it for VBL sync. Line 153
    // reads 0 after its first M-cycle (the LY=153 quirk).
    let ly_reg = if ly == 153 && self.scanline_cycles >= 4 { 0 } else { ly };
    mem.write(reg::LY, ly_reg);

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
    // Pan Docs and Mooneye ppu/intr_2 put the STAT bits one M-cycle (4 dots)
    // behind the events that raise the STAT interrupt. `vis_*` is the state
    // 4 dots earlier: the visible mode bits and the mode-0 and mode-1 edges
    // use it. The mode-2 edge is at the line start, and the LYC flag is only
    // compared from dot 4.
    let dot = self.scanline_cycles;
    let (vis_dot, vis_vbl) = if dot >= 4 {
      (dot - 4, in_vbl)
    } else {
      (dot + CYCLES_PER_SCANLINE - 4, self.line == 0)
    };
    let end = Self::mode3_end(ly, mem);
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
    let lyc = mem.read(reg::LYC);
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
    let mut stat = mem.read(reg::STAT) & 0b1111_1000;
    stat |= vis_mode & 0x03;
    if lyc_eq {
      stat |= 0x04;
    }
    mem.write(reg::STAT, stat);

    // STAT interrupt (IF bit 1): the level is latched on its rising edge.
    let raw_mode = if in_vbl { 1 } else if dot < 80 { 2 } else if dot < end { 3 } else { 0 };
    let lyc_irq = compared(dot) == Some(lyc);
    let mode2_edge = dot < 80 && self.line <= 144 && !first;
    let cond = (lyc_irq && (stat & 0x40 != 0))
      || (mode2_edge && (stat & 0x20 != 0))
      || (raw_mode == 0 && (stat & 0x08 != 0))
      || (raw_mode == 1 && (stat & 0x10 != 0));
    // The DMG STAT write bug: a STAT write sets every source for a moment,
    // so HBlank, VBlank or LY=LYC raise the interrupt whatever their enable
    // bits (SameBoy `GB_CONFLICT_STAT_DMG`).
    let glitch = mem.take_stat_write_glitch() && (lyc_irq || raw_mode == 0 || raw_mode == 1);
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
    let lock_end = end + 4;
    let mode3 = visible && (84..lock_end).contains(&dot);
    let scan = visible && !first;
    mem.set_ppu_locks(PpuLocks {
      oam_read: mode3 || (scan && dot < 84),
      oam_write: mode3 || (scan && (4..80).contains(&dot)),
      vram_read: mode3 || (scan && dot == 80),
      vram_write: mode3,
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
  }

  /// Dot at which mode 3 ends on visible line `ly`: 172 dots plus the
  /// penalties of Pan Docs "Rendering": SCX mod 8, the window starting on the
  /// line, and each sprite on the line (six dots, plus an alignment wait when
  /// it is the first sprite on its tile).
  fn mode3_end(ly: u8, mem: &Memory) -> u32 {
    let lcdc = Lcdc::from_bits_truncate(mem.read(reg::LCDC));
    let scx = u32::from(mem.read(reg::SCX) & 7);
    let mut end = 252 + scx;
    let wx = mem.read(reg::WX);
    if lcdc.contains(Lcdc::WINDOW_ON) && mem.read(reg::WY) <= ly && wx <= 166 {
      end += 6;
    }
    if !lcdc.contains(Lcdc::SPRITES_ON) {
      return end;
    }
    let height: u8 = if lcdc.contains(Lcdc::TALL_SPRITES) { 16 } else { 8 };
    let mut tile_seen = [false; 32];
    let mut count = 0;
    let mut penalty = 0;
    for i in 0..40usize {
      if count == 10 {
        break;
      }
      if ly.wrapping_sub(mem.sprite(i).0.wrapping_sub(16)) >= height {
        continue;
      }
      count += 1;
      let x = u32::from(mem.sprite(i).1);
      // X=0 is off screen to the left but still fetched, and still costs.
      if x >= 168 {
        continue;
      }
      penalty += 6;
      let tile = ((x + scx) / 8) as usize;
      if !tile_seen[tile] {
        tile_seen[tile] = true;
        penalty += 5u32.saturating_sub((x + scx) % 8);
      }
    }
    // Mooneye intr_2_mode0_timing_sprites puts the sprites' end of mode 3
    // 3 dots before the Pan Docs penalty would here: they cost floor(P/4)
    // M-cycles, where SCX costs ceil(SCX/4).
    end + penalty.saturating_sub(3)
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
      win_line: self.win_line,
      scanline_cycles: self.scanline_cycles,
      // Both buffers: the published frame, and the frame being drawn into.
      // A snapshot taken mid-frame needs the lines drawn so far, or the
      // frame published after the restore would show stale lines at the top.
      framebuffer: self.framebuffer.front.clone(),
      back: self.framebuffer.back.clone(),
      line_ids: self.line_ids.into(),
      line_prio: self.line_prio.into(),
      stat_irq_line: self.stat_irq_line,
      first_line_after_on: self.first_line_after_on,
      hdma_prev_hblank: self.hdma_prev_hblank,
      vblanks: self.vblanks,
    }
  }

  /// Restore timing and line-buffer state. Both framebuffers are copied back
  /// into the live buffers rather than swapped, so a restored state draws
  /// over the same allocations the engine handed out. The frame being drawn
  /// into comes back mid-frame, as it was when the snapshot was taken.
  ///
  /// Check a snapshot against this PPU before any of it is applied: the
  /// line counters must be in range, and the buffers must be the sizes this
  /// PPU allocates. Returns the offending field's name.
  pub(crate) fn check_snapshot(&self, state: &PpuSaveState) -> Result<(), SaveStateError> {
    if state.line >= LINES_PER_FRAME {
      return Err(SaveStateError::Invalid { field: "ppu.line" });
    }
    if state.win_line >= LINES_PER_FRAME {
      return Err(SaveStateError::Invalid { field: "ppu.win_line" });
    }
    if state.scanline_cycles >= CYCLES_PER_SCANLINE {
      return Err(SaveStateError::Invalid { field: "ppu.scanline_cycles" });
    }
    if state.framebuffer.len() != self.framebuffer.front.len() {
      return Err(SaveStateError::Invalid { field: "ppu.framebuffer" });
    }
    if state.back.len() != self.framebuffer.back.len() {
      return Err(SaveStateError::Invalid { field: "ppu.back" });
    }
    if state.line_ids.len() != self.line_ids.len() {
      return Err(SaveStateError::Invalid { field: "ppu.line_ids" });
    }
    if state.line_prio.len() != self.line_prio.len() {
      return Err(SaveStateError::Invalid { field: "ppu.line_prio" });
    }
    Ok(())
  }

  /// Restore the PPU. [`PPU::check_snapshot`] must have passed for `state`.
  pub(crate) fn restore(&mut self, state: &PpuSaveState) {
    self.line = state.line;
    self.win_line = state.win_line;
    self.scanline_cycles = state.scanline_cycles;
    assert_eq!(
      self.framebuffer.back.len(),
      state.back.len(),
      "PPU snapshot framebuffer length does not match the live one"
    );
    self.framebuffer.front.copy_from_slice(&state.framebuffer);
    self.framebuffer.back.copy_from_slice(&state.back);
    self.line_ids.copy_from_slice(&state.line_ids);
    self.line_prio.copy_from_slice(&state.line_prio);
    self.stat_irq_line = state.stat_irq_line;
    self.first_line_after_on = state.first_line_after_on;
    self.hdma_prev_hblank = state.hdma_prev_hblank;
    self.vblanks = state.vblanks;
  }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct PpuSaveState {
  line: u8,
  win_line: u8,
  scanline_cycles: u32,
  framebuffer: Box<[u16]>,
  back: Box<[u16]>,
  line_ids: Box<[u8]>,
  line_prio: Box<[bool]>,
  stat_irq_line: bool,
  first_line_after_on: bool,
  hdma_prev_hblank: bool,
  vblanks: u64,
}
