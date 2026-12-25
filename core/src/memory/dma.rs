//! The two DMA controllers' state: VRAM DMA ($FF51-$FF55, CGB) and OAM DMA
//! ($FF46). The bytes move in `bus/dma.rs`, which can reach every source.

use super::Memory;
use crate::SystemMode;
use crate::time::Speed;

/// General-Purpose / `HBlank` DMA ($FF51-$FF55) controller state. Models the
/// transfer bookkeeping only: the byte movement itself runs in the bus
/// (GDMA, synchronous) or the engine (`HBlank`, paced), since a source can
/// live in ROM/SRAM which [`Memory`] alone cannot reach.
#[derive(Default)]
pub(super) struct Hdma {
  /// Current source (FF51 hi + FF52 lo, lower four bits cleared), moved on by
  /// each transfer as it copies.
  src: u16,
  /// Current destination (FF53 hi + FF54 lo, masked to VRAM), moved on by each
  /// transfer as it copies.
  dst: u16,
  /// Blocks transferred so far in a paced `HBlank` run. Kept in save states;
  /// the registers above are what addresses the next block.
  blocks_done: u8,
  /// 16-byte blocks remaining in the transfer: one to 128, because
  /// FF55's length field is seven bits of blocks-minus-one (Pan Docs
  /// $FF55: lengths of $10-$800 bytes, defined by values $00-$7F),
  /// so a `u8` holds the count without truncation.
  blocks_remaining: u8,
  /// A transfer is currently running (GDMA mid-copy or a paced `HBlank` run).
  active: bool,
  /// Manually stopped (`HBlank` stop via writing bit 7 = 0): the readback
  /// keeps reporting the remaining count but with the "not active" bit set.
  terminated: bool,
  /// The PPU latches this when a visible-line `HBlank` is entered while HDMA
  /// runs; the engine drains one block per such entry.
  hblank_pending: bool,
}

impl Hdma {
  /// Readback byte for FF55. Pan Docs $FF55 ("Confirming if the DMA
  /// Transfer is Active"): bit 7 is the *inverted* active flag, so
  /// 0 = running and 1 = not active, and bits 6-0 report the remaining
  /// length as blocks-minus-one. While running it therefore reports
  /// the remaining length with the active bit clear; a manual stop
  /// keeps that count but sets the "not active" bit; an idle or
  /// completed transfer reads $FF.
  fn status(&self) -> u8 {
    let remaining = self.blocks_remaining.saturating_sub(1);
    if self.active {
      remaining & 0x7F
    } else if self.terminated {
      0x80 | (remaining & 0x7F)
    } else {
      0xFF
    }
  }

  /// The source and destination for the next block. They are the live
  /// registers: each transfer moves them on by the bytes it copied, so a
  /// later transfer that only rewrites the length continues where the last
  /// one stopped (SameBoy and Gambatte both behave this way, and Polished
  /// Crystal's Pokédex relies on it). Wraps: an overflow must not panic a
  /// debug build.
  fn block(&self) -> (u16, u16) {
    (self.src, self.dst)
  }

  /// Move the source and destination on by `bytes`, as a transfer that copied
  /// that many does. The destination runs on past VRAM's end, where the
  /// transfer stops, rather than wrapping back into it.
  fn step(&mut self, bytes: u16) {
    self.src = self.src.wrapping_add(bytes);
    self.dst = self.dst.wrapping_add(bytes);
  }

  /// Snapshot the DMA bookkeeping: bases, block counters, and the latched
  /// `HBlank` request the engine has not drained yet.
  pub(super) fn snapshot(&self) -> HdmaSaveState {
    HdmaSaveState {
      src: self.src,
      dst: self.dst,
      blocks_done: self.blocks_done,
      blocks_remaining: self.blocks_remaining,
      active: self.active,
      terminated: self.terminated,
      hblank_pending: self.hblank_pending,
    }
  }

  /// Restore the DMA bookkeeping.
  pub(super) fn restore(&mut self, state: &HdmaSaveState) {
    self.src = state.src;
    self.dst = state.dst;
    self.blocks_done = state.blocks_done;
    self.blocks_remaining = state.blocks_remaining;
    self.active = state.active;
    self.terminated = state.terminated;
    self.hblank_pending = state.hblank_pending;
  }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct HdmaSaveState {
  src: u16,
  dst: u16,
  blocks_done: u8,
  blocks_remaining: u8,
  active: bool,
  terminated: bool,
  hblank_pending: bool,
}

impl HdmaSaveState {
  /// Whether a running transfer has a block left, of at most 128 in all.
  pub(super) fn is_valid(&self) -> bool {
    !(self.active || self.hblank_pending)
      || (self.blocks_remaining > 0
        && u16::from(self.blocks_done) + u16::from(self.blocks_remaining)
          <= 128)
  }
}

/// M-cycles between the $FF46 write and the first byte copied. Mooneye
/// oam_dma_timing and the instruction-timing ROMs, which time themselves
/// against DMA, fix this at two. The whole transfer then takes 162 M-cycles.
const DMA_DELAY: u8 = 2;

/// An OAM DMA transfer in progress: one byte per M-cycle, 160 in all.
#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct OamDma {
  page: u8,
  next: u8,
  active: bool,
  delay: u8,
  /// The byte the transfer copied last. A CPU read on the same bus as the
  /// transfer's source gets this value (the bus conflict).
  last: u8,
  /// Whether this transfer replaced one that held the bus.
  restarted: bool,
  /// A CPU write's value on the transfer's source bus this M-cycle, which
  /// the transfer copies instead of its source byte.
  bus: Option<u8>,
}

impl OamDma {
  pub(super) fn blocks_bus(&self) -> bool {
    self.active && (self.delay == 0 || self.restarted)
  }

  /// Whether a running transfer has a byte left, of 160 in all.
  pub(super) fn is_valid(self) -> bool {
    self.next < 160 || (self.next == 160 && !self.active)
  }
}

impl Memory {
  /// Store one HDMA address byte (FF51-FF54), assembling the 16-bit
  /// source or destination and masking per Pan Docs "LCD VRAM DMA
  /// Transfers": the source's lower four bits "will be ignored and
  /// treated as 0" (FF51-FF52), and only the destination's bits 12-4
  /// are respected — "the upper 3 bits are ignored either (destination
  /// is always in VRAM)" (FF53-FF54).
  pub(crate) fn set_hdma_addr(&mut self, reg: u16, value: u8) {
    let h = &mut self.hdma;
    match reg {
      0xFF51 => h.src = (u16::from(value) << 8) | (h.src & 0x00FF),
      0xFF52 => h.src = (h.src & 0xFF00) | u16::from(value),
      0xFF53 => h.dst = (u16::from(value) << 8) | (h.dst & 0x00FF),
      0xFF54 => h.dst = (h.dst & 0xFF00) | u16::from(value),
      _ => {}
    }
    // Pan Docs "LCD VRAM DMA Transfers" FF51-FF52: the source is
    // 16-byte aligned, so the low nibble is silently discarded rather
    // than clamped — a game that writes $1234 still copies from $1230.
    h.src &= 0xFFF0;
    // Pan Docs FF53-FF54: the destination is *remapped*, not merely
    // masked — bit 15 is OR'd in, so $0000 reads back as $8000 and every
    // destination stays inside $8000-$9FF0. Do not "fix" this into a
    // mask; the OR is what forces the VRAM window.
    h.dst = (h.dst & 0x1FF0) | 0x8000;
  }

  /// Current masked source base ($FF51/$FF52).
  pub(crate) fn hdma_src(&self) -> u16 {
    self.hdma.src
  }

  /// Current masked destination base ($FF53/$FF54), within VRAM.
  pub(crate) fn hdma_dst(&self) -> u16 {
    self.hdma.dst
  }

  /// Current paced-HBlank block's source and destination bases. Both advance
  /// sixteen bytes per transferred block from the masked $FF51-$FF54 bases.
  pub(crate) fn hdma_block(&self) -> (u16, u16) {
    self.hdma.block()
  }

  /// Whether a DMA transfer is currently running ($FF55 bit 7).
  pub(crate) fn hdma_active(&self) -> bool {
    self.hdma.active
  }

  /// Readback byte for $FF55.
  pub(crate) fn hdma_status(&self) -> u8 {
    self.hdma.status()
  }

  /// Whether HDMA ($FF51-$FF55) is live. CGB-only hardware; on DMG the
  /// registers are unmapped — writes are a no-op and reads return $FF.
  pub(crate) fn hdma_enabled(&self) -> bool {
    self.cgb()
  }

  /// Start a paced `HBlank` transfer of `blocks` sixteen-byte blocks.
  pub(crate) fn start_hblank(&mut self, blocks: u8) {
    let h = &mut self.hdma;
    h.blocks_done = 0;
    h.blocks_remaining = blocks;
    h.active = true;
    h.terminated = false;
  }

  /// End a synchronous GDMA, after it copied `copied` bytes: the registers
  /// move on past them, running clears and $FF55 reads back $FF. An
  /// overflowed run passes 0, since nothing more was copied.
  pub(crate) fn finish_gdma(&mut self, copied: u16) {
    self.hdma.step(copied);
    self.hdma.active = false;
    self.hdma.terminated = false;
  }

  /// Manually stop a running transfer, keeping the remaining count in the
  /// readback but reporting "not active" (Pan Docs $FF55 bit 7 stop).
  pub(crate) fn terminate(&mut self) {
    self.hdma.active = false;
    self.hdma.terminated = true;
  }

  /// Drain one `HBlank` block: drop a block, and clear running when the
  /// transfer is exhausted.
  pub(crate) fn advance_hdma_block(&mut self) {
    let h = &mut self.hdma;
    h.blocks_done += 1;
    h.blocks_remaining -= 1;
    h.step(16);
    if h.blocks_remaining == 0 {
      h.active = false;
      h.terminated = false;
    }
  }

  /// PPU signal: a visible-line `HBlank` was entered while HDMA runs. The
  /// engine drains one block per such entry.
  pub(crate) fn set_hdma_hblank_pending(&mut self, pending: bool) {
    self.hdma.hblank_pending = pending;
  }

  /// Whether the engine should drain one `HBlank` block now.
  pub(crate) fn hdma_hblank_pending(&self) -> bool {
    self.hdma.hblank_pending
  }

  /// Acknowledge a drained `HBlank` block.
  pub(crate) fn clear_hdma_hblank_pending(&mut self) {
    self.hdma.hblank_pending = false;
  }

  /// Hold the CPU for `blocks` VRAM DMA blocks of 16 bytes: 8 M-cycles
  /// each, 16 in double speed (the same time either way), plus two.
  pub(crate) fn add_dma_stall(&mut self, blocks: u32) {
    let per_block = if self.speed == Speed::Double { 16 } else { 8 };
    // Two M-cycles to start and stop (fitted to Gambatte's dma cycle tests).
    self.dma_stall += blocks * per_block + 2;
  }

  pub(crate) fn dma_stall_pending(&self) -> bool {
    self.dma_stall > 0
  }

  pub(crate) fn take_dma_stall(&mut self) -> u32 {
    std::mem::take(&mut self.dma_stall)
  }

  /// Begin an OAM DMA transfer from `page << 8`. A transfer already running
  /// is replaced, as a write to $FF46 restarts it.
  pub(crate) fn start_oam_dma(&mut self, page: u8) {
    self.oam_dma = OamDma {
      page,
      next: 0,
      active: true,
      delay: DMA_DELAY,
      last: 0,
      restarted: self.oam_dma.blocks_bus(),
      bus: None,
    };
  }

  /// Whether an OAM DMA transfer holds the bus. While it does, the CPU
  /// reaches only HRAM (Pan Docs "OAM DMA bus conflicts"). A fresh transfer
  /// takes the bus once its start delay is over; a restarted one keeps the
  /// bus through it, as the transfer it replaces runs on until then
  /// (Mooneye oam_dma_start).
  pub(crate) fn oam_dma_active(&self) -> bool {
    self.oam_dma.blocks_bus()
  }

  /// The page the running transfer reads from.
  pub(crate) fn oam_dma_page(&self) -> u8 {
    self.oam_dma.page
  }

  /// The byte the transfer copied last.
  pub(crate) fn oam_dma_last(&self) -> u8 {
    self.oam_dma.last
  }

  /// The address the transfer reads its next byte from. On DMG it reads
  /// $E000 and up from WRAM, $2000 lower, OAM and I/O included (Mooneye
  /// oam_dma/sources-GS).
  fn oam_dma_source(&self) -> u16 {
    let source =
      (u16::from(self.oam_dma.page) << 8) | u16::from(self.oam_dma.next);
    if self.mode == SystemMode::Dmg && source >= 0xE000 {
      source - 0x2000
    } else {
      source
    }
  }

  pub(crate) fn set_oam_dma_bus(&mut self, value: u8) {
    self.oam_dma.bus = Some(value);
  }

  pub(crate) fn take_oam_dma_bus(&mut self) -> Option<u8> {
    self.oam_dma.bus.take()
  }

  /// The address the transfer reads in the current M-cycle, if it copies a
  /// byte in it.
  pub(crate) fn oam_dma_reading(&self) -> Option<u16> {
    (self.oam_dma.active && self.oam_dma.delay == 0)
      .then(|| self.oam_dma_source())
  }

  pub(crate) fn oam_dma_record(&mut self, byte: u8) {
    self.oam_dma.last = byte;
  }

  /// Whether an OAM DMA transfer is running (even if still in its start delay).
  #[inline]
  pub(crate) fn oam_dma_running(&self) -> bool {
    self.oam_dma.active
  }

  /// The next byte of the transfer: its source address and its OAM index.
  /// Advances the transfer, which ends after 160 bytes.
  pub(crate) fn oam_dma_next(&mut self) -> Option<(u16, usize)> {
    if !self.oam_dma.active {
      return None;
    }
    if self.oam_dma.delay > 0 {
      self.oam_dma.delay -= 1;
      return None;
    }
    let index = usize::from(self.oam_dma.next);
    let source = self.oam_dma_source();
    self.oam_dma.next += 1;
    if self.oam_dma.next == 160 {
      self.oam_dma.active = false;
    }
    Some((source, index))
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn hdma_block_source_wraps_instead_of_overflowing() {
    let mut hdma = Hdma {
      src: 0xFFF0,
      dst: 0x9FF0,
      ..Hdma::default()
    };
    hdma.step(16);
    assert_eq!(hdma.block(), (0x0000, 0xA000));
  }

  #[test]
  fn a_running_transfer_with_no_block_left_is_invalid() {
    let mut hdma = Hdma::default();
    assert!(hdma.snapshot().is_valid());
    hdma.active = true;
    assert!(!hdma.snapshot().is_valid());
    hdma.blocks_remaining = 128;
    assert!(hdma.snapshot().is_valid());

    let ended = OamDma {
      next: 160,
      ..OamDma::default()
    };
    assert!(ended.is_valid());
    assert!(
      !OamDma {
        active: true,
        ..ended
      }
      .is_valid()
    );
  }
}
