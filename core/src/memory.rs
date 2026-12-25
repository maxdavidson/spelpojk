//! Plain memory: VRAM, WRAM, OAM, HRAM, miscellaneous I/O, and the
//! interrupt registers.
//!
//! Address ranges owned by devices (cartridge, APU, timer, serial) are
//! routed by the bus and never reach here.
//!
//! Every field is private. Other modules go through [`Memory::read`] /
//! [`Memory::write`] for the memory map, or the named accessors below
//! for the handful of operations that are not plain addressable state
//! (explicit VRAM bank, OAM as sprite records, palette lookup, IF).

use crate::SystemMode;
use crate::engine::SaveStateError;
use crate::interrupts::Interrupts;
use crate::time::Speed;

/// Register addresses that more than one module needs to name. Kept
/// here so no caller carries a bare magic index across a module edge.
pub(crate) mod reg {
  /// LCD Control.
  pub(crate) const LCDC: u16 = 0xFF40;
  /// LCD Status.
  pub(crate) const STAT: u16 = 0xFF41;
  /// Background Scroll Y.
  pub(crate) const SCY: u16 = 0xFF42;
  /// Background Scroll X.
  pub(crate) const SCX: u16 = 0xFF43;
  /// Current LY.
  pub(crate) const LY: u16 = 0xFF44;
  /// LY Compare.
  pub(crate) const LYC: u16 = 0xFF45;
  /// Background Palette.
  pub(crate) const BGP: u16 = 0xFF47;
  /// Object Palette 0.
  pub(crate) const OBP0: u16 = 0xFF48;
  /// Object Palette 1.
  pub(crate) const OBP1: u16 = 0xFF49;
  /// Window Y position.
  pub(crate) const WY: u16 = 0xFF4A;
  /// Window X position.
  pub(crate) const WX: u16 = 0xFF4B;
  /// OAM DMA source page.
  pub(crate) const OAM_DMA: u16 = 0xFF46;
  /// VRAM bank select. Test fixtures only; production reaches VRAM
  /// through [`Memory::vram_at`] and the CPU through `write`.
  #[cfg(test)]
  pub(crate) const VBK: u16 = 0xFF4F;
  /// Background palette index. Test fixtures only.
  #[cfg(test)]
  pub(crate) const BCPS: u16 = 0xFF68;
  /// Background palette data. Test fixtures only.
  #[cfg(test)]
  pub(crate) const BCPD: u16 = 0xFF69;
  /// Object palette index. Test fixtures only.
  #[cfg(test)]
  pub(crate) const OCPS: u16 = 0xFF6A;
  /// Object palette data. Test fixtures only.
  #[cfg(test)]
  pub(crate) const OCPD: u16 = 0xFF6B;
}

/// General-Purpose / `HBlank` DMA ($FF51-$FF55) controller state. Models the
/// transfer bookkeeping only: the byte movement itself runs in the bus
/// (GDMA, synchronous) or the engine (`HBlank`, paced), since a source can
/// live in ROM/SRAM which [`Memory`] alone cannot reach.
#[derive(Default)]
struct Hdma {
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
}

pub(crate) struct Memory {
  /// Video RAM, both CGB banks (8 KiB each). Bank 0 also holds the tile
  /// maps; bank 1 holds the tile data for attribute-selected tiles plus
  /// a second copy of the maps used as attribute maps.
  vram: [[u8; 0x2000]; 2],

  /// Work RAM, all 8 CGB banks (4 KiB each). Bank 0 is fixed at
  /// $C000; SVBK selects one of banks 1-7 into $D000.
  wram: [[u8; 0x1000]; 8],

  /// Stored VBK bit 0 / SVBK bits 0-2 (writes are masked; CGB only).
  vbk: u8,
  svbk: u8,

  /// CGB background palette RAM: 8 palettes x 4 colors x 2 bytes
  /// (15-bit BGR, little-endian). Indexed by BCPS.
  pal_bg: [u8; 64],
  /// CGB object palette RAM, indexed by OCPS.
  pal_obj: [u8; 64],
  /// Stored palette-spec bytes (index bits 0-5 + auto-increment bit 7;
  /// bit 6 reads 0). CGB only.
  pal_bg_idx: u8,
  pal_obj_idx: u8,

  /// KEY1 ($FF4D) switch-armed bit, and the CPU clock speed it
  /// selects once STOP runs the handshake. CGB only; DMG reads $FF.
  key1_armed: bool,
  speed: Speed,

  /// Hardware mode: DMG ignores the banking registers (pure DMG
  /// behavior: single VRAM bank, fixed WRAM bank 1).
  mode: SystemMode,

  /// Object Attribute Memory (160 bytes for 40 sprites)
  oam: [u8; 0xA0],

  /// Miscellaneous I/O registers ($FF00-$FF7F except device ranges).
  io: [u8; 0x80],

  /// High RAM (127 bytes, fast internal RAM)
  hram: [u8; 0x7F],

  /// Interrupt Enable register (0xFFFF)
  ie: u8,

  /// General-Purpose / `HBlank` DMA controller ($FF51-$FF55). CGB only; DMG
  /// ignores the registers entirely.
  hdma: Hdma,
  oam_dma: OamDma,
  /// OAM and VRAM access locks, set by the PPU from its mode.
  ppu_locks: PpuLocks,
  /// OAM row being scanned, while the OAM bug can corrupt it (mode 2, DMG).
  oam_bug_row: Option<u8>,
  /// A STAT write on DMG, for the PPU's next tick (the STAT write bug).
  stat_write_glitch: bool,
  /// M-cycles the CPU is still held by a VRAM DMA.
  dma_stall: u32,
  /// A DMG palette write's first dot: the register reads old OR new
  /// (address, value) until the PPU's next dot.
  palette_glitch: Option<(u16, u8)>,
}

impl Memory {
  /// DMG memory. Test shorthand (all unit tests use DMG memory);
  /// production builds through [`Memory::new_in_mode`].
  #[cfg(test)]
  pub fn new() -> Self {
    Self::new_in_mode(SystemMode::Dmg)
  }

  pub fn new_in_mode(mode: SystemMode) -> Self {
    Self {
      vram: std::array::from_fn(|_| [0u8; 0x2000]),
      wram: std::array::from_fn(|_| [0u8; 0x1000]),
      vbk: 0,
      svbk: 0,
      pal_bg: [0u8; 64],
      pal_obj: [0u8; 64],
      pal_bg_idx: 0,
      pal_obj_idx: 0,
      key1_armed: false,
      speed: Speed::Normal,
      oam: [0u8; 0xA0],
      // Post-boot palette defaults the boot ROM leaves behind: identity
      // BGP ($FC) and blank OBJ palettes ($FF) (Pan Docs "Power Up
      // Sequence": the boot ROM writes these on its way out). On CGB
      // these DMG-compat registers are vestigial (rendering reads the
      // palette RAM), but they still read back the boot values; on DMG
      // they are live.
      io: {
        let mut io = [0u8; 0x80];
        io[0x47] = 0xFC; // BGP
        io[0x48] = 0xFF; // OBP0
        io[0x49] = 0xFF; // OBP1
        // Post-boot hardware state (Pan Docs "Power Up Sequence"
        // "Hardware registers", at PC=$0100): the boot ROM leaves the
        // LCD on ($91) after playing the logo animation, so the game
        // starts with a running PPU. Starting with LCDC=$00 instead
        // freezes the PPU under the LCD-off gate (no LY advance, no
        // VBLANK) and hangs boot in `Init.wait` polling LY — a black
        // screen. IF=$01 reads back $E1 (VBlank pending, upper bits
        // hardwired 1).
        io[0x40] = 0x91; // LCDC: LCD on, unsigned tiles, map $9800, BG on
        io[0x0F] = 0x01; // IF: VBlank pending at handoff
        io
      },
      hram: [0u8; 0x7F],
      ie: 0,
      hdma: Hdma::default(),
      oam_dma: OamDma::default(),
      ppu_locks: PpuLocks::default(),
      oam_bug_row: None,
      stat_write_glitch: false,
      dma_stall: 0,
      palette_glitch: None,
      mode,
    }
  }

  /// Current CPU clock speed. Normal speed on DMG hardware, where the
  /// banking registers that drive the switch don't exist.
  pub(crate) fn speed(&self) -> Speed {
    self.speed
  }

  /// Hardware mode this memory behaves as.
  pub(crate) fn mode(&self) -> SystemMode {
    self.mode
  }

  /// One VRAM byte from an explicit bank (0 or 1), bypassing the
  /// selected bank. The PPU uses this for CGB tile-bank attributes;
  /// outside CGB mode every lookup collapses to bank 0.
  pub(crate) fn vram_at(&self, bank: u8, offset: usize) -> u8 {
    debug_assert!(offset < 0x2000);
    // Pan Docs "VRAM memory map": "Bank 1 does not exist except on
    // CGB, where it can be switched to (only in CGB Mode) using the
    // VBK register." So on DMG the mask evaluates to zero and a
    // request for bank 1 — bank-1 attribute data, say — silently lands
    // on bank 0's bytes instead of failing loudly.
    let bank = usize::from(bank & 0x01) & self.cgb_bank_mask();
    self.vram[bank][offset & 0x1FFF]
  }

  /// OAM entry `i` (0-39) as `(y, x, tile, attributes)`.
  pub(crate) fn sprite(&self, i: usize) -> (u8, u8, u8, u8) {
    debug_assert!(i < 40);
    let o = i * 4;
    (
      self.oam[o],
      self.oam[o + 1],
      self.oam[o + 2],
      self.oam[o + 3],
    )
  }

  /// Record the OAM row the PPU is scanning, or `None` when the OAM bug cannot
  /// corrupt anything (not mode 2, or LCD off).
  pub(crate) fn set_oam_bug_row(&mut self, row: Option<u8>) {
    self.oam_bug_row = row;
  }

  /// The OAM bug's read-with-increment case (POP and RET's first read, and
  /// LD A,(HL+) and LD A,(HL-)): the row before the previous one takes the
  /// previous row, and the previous row takes a mix of the rows around it,
  /// before the ordinary read corruption (`SameBoy`). Rows 4 to 18 only.
  pub(crate) fn oam_bug_read_idu(&mut self) {
    let Some(row) = self.oam_bug_row else { return };
    if self.mode != SystemMode::Dmg || self.oam_dma.blocks_bus() {
      return;
    }
    // Rows 0-3 and 19 get the ordinary read corruption only.
    if !(4..=18).contains(&row) {
      self.oam_bug_access(false);
      return;
    }
    let cur = usize::from(row) * 8;
    let prev = cur - 8;
    let pp = cur - 16;
    let word =
      |oam: &[u8; 160], at: usize| u16::from_be_bytes([oam[at], oam[at + 1]]);
    let x = word(&self.oam, pp);
    let a = word(&self.oam, cur);
    let b = word(&self.oam, prev);
    let d = word(&self.oam, prev + 4);
    let new_prev0 = (b & (x | a | d)) | (x & a & d);
    let mut row_prev: [u16; 4] =
      std::array::from_fn(|k| word(&self.oam, prev + 2 * k));
    row_prev[0] = new_prev0;
    for base in [pp, cur] {
      for (k, value) in row_prev.iter().enumerate() {
        let [hi, lo] = value.to_be_bytes();
        self.oam[base + 2 * k] = hi;
        self.oam[base + 2 * k + 1] = lo;
      }
    }
    // Then the ordinary read corruption, on the rows now equal to `prev`.
    self.oam_bug_access(false);
  }

  /// The OAM bug (Pan Docs "OAM Corruption Bug"): a CPU access to $FE00-$FEFF
  /// during mode 2 corrupts the row being scanned, using the row before it.
  /// DMG only. Writes copy the previous row into words 1-3 and mix word 0.
  /// Reads mix word 0 and copy words 1-3.
  pub(crate) fn oam_bug_access(&mut self, write: bool) {
    let Some(row) = self.oam_bug_row else { return };
    if self.mode != SystemMode::Dmg || self.oam_dma.blocks_bus() || row == 0 {
      return;
    }
    let cur = usize::from(row) * 8;
    let prev = cur - 8;
    let word =
      |oam: &[u8; 160], at: usize| u16::from_be_bytes([oam[at], oam[at + 1]]);
    let p: [u16; 4] = std::array::from_fn(|k| word(&self.oam, prev + 2 * k));
    let c: [u16; 4] = std::array::from_fn(|k| word(&self.oam, cur + 2 * k));
    let w0 = if write {
      ((c[0] ^ p[2]) & (p[0] ^ p[2])) ^ p[2]
    } else {
      p[0] | (c[0] & p[2])
    };
    let new = [w0, p[1], p[2], p[3]];
    // A read also rewrites the previous row's word 0 (SameBoy).
    if !write {
      let [hi, lo] = w0.to_be_bytes();
      self.oam[prev] = hi;
      self.oam[prev + 1] = lo;
    }
    for (k, value) in new.iter().enumerate() {
      let [hi, lo] = value.to_be_bytes();
      self.oam[cur + 2 * k] = hi;
      self.oam[cur + 2 * k + 1] = lo;
    }
  }

  /// What the DMG boot ROM leaves in VRAM: the cartridge's Nintendo logo
  /// (`logo`, header $0104-$0133) as tiles 1-24 with each bit doubled, the
  /// (R) mark as tile 25, and the tile map that shows them (Pan Docs "Power
  /// Up Sequence"; the boot ROM's logo routine). Games and tests can rely on
  /// it: Mealybug's object tests draw tile 25.
  pub(crate) fn load_boot_logo(&mut self, logo: &[u8]) {
    let vram = &mut self.vram[0];
    // Each nibble becomes one byte with its bits doubled, written as two
    // rows of bit plane 0.
    let double = |nibble: u8| -> u8 {
      (0..4).fold(0u8, |acc, bit| {
        let set = (nibble >> (3 - bit)) & 1;
        acc | (set * 0b11) << (6 - 2 * bit)
      })
    };
    let mut at = 0x0010;
    for &byte in logo.iter().take(48) {
      for nibble in [byte >> 4, byte & 0x0F] {
        let row = double(nibble);
        vram[at] = row;
        vram[at + 2] = row;
        at += 4;
      }
    }
    const REGISTERED: [u8; 8] =
      [0x3C, 0x42, 0xB9, 0xA5, 0xB9, 0xA5, 0x42, 0x3C];
    for (row, &bits) in REGISTERED.iter().enumerate() {
      vram[0x0190 + row * 2] = bits;
    }
    vram[0x1910] = 0x19;
    for (i, tile) in (1..=12u8).enumerate() {
      vram[0x1904 + i] = tile;
      vram[0x1924 + i] = tile + 12;
    }
  }

  /// A plain LCD register ($FF40 and $FF42-$FF4B) as [`Memory::read`]
  /// returns it, without the address decode: the PPU reads these every
  /// dot. STAT ($FF41) is stored here too, without the bit 7 `read` forces.
  #[inline]
  pub(crate) fn io_reg(&self, address: u16) -> u8 {
    debug_assert!((0xFF40..=0xFF4B).contains(&address));
    self.io[usize::from(address & 0x7F)]
  }

  /// Store a plain LCD register ($FF40-$FF4B) as [`Memory::write`] does.
  #[inline]
  pub(crate) fn set_io_reg(&mut self, address: u16, value: u8) {
    debug_assert!((0xFF40..=0xFF4B).contains(&address));
    self.io[usize::from(address & 0x7F)] = value;
  }

  pub(crate) fn set_palette_glitch(&mut self, address: u16, value: u8) {
    self.palette_glitch = Some((address, value));
  }

  pub(crate) fn clear_palette_glitch(&mut self) {
    self.palette_glitch = None;
  }

  /// A palette register as the LCD reads it: in a DMG write's first dot,
  /// the old and new values ORed.
  pub(crate) fn palette(&self, address: u16) -> u8 {
    match self.palette_glitch {
      Some((at, value)) if at == address => value,
      _ => self.io_reg(address),
    }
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

  pub(crate) fn set_stat_write_glitch(&mut self) {
    self.stat_write_glitch = true;
  }

  pub(crate) fn take_stat_write_glitch(&mut self) -> bool {
    std::mem::take(&mut self.stat_write_glitch)
  }

  /// The PPU's access locks: OAM during modes 2 and 3, VRAM during mode 3.
  pub(crate) fn set_ppu_locks(&mut self, locks: PpuLocks) {
    self.ppu_locks = locks;
  }

  pub(crate) fn ppu_locks(&self) -> PpuLocks {
    self.ppu_locks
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

  /// Write one OAM byte, by absolute OAM offset. Only OAM DMA (which
  /// copies 160 bytes verbatim) and its tests need this; everything
  /// else reaches OAM through the memory map.
  pub(crate) fn set_oam(&mut self, offset: usize, value: u8) {
    debug_assert!(offset < self.oam.len());
    self.oam[offset] = value;
  }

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

  /// Whether this memory behaves as CGB hardware. Gates the CGB-only
  /// registers (banking, HDMA, the IR port, PCM readback); on DMG they
  /// are unmapped and read $FF.
  pub(crate) fn cgb(&self) -> bool {
    self.mode == SystemMode::Cgb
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

  /// Raise the given interrupts in IF. The single place IF is mutated,
  /// so no device needs to know where IF lives.
  pub(crate) fn request_interrupt(&mut self, interrupts: Interrupts) {
    self.io[0x0F] |= interrupts.bits();
  }

  /// Run the KEY1/STOP speed-switch handshake: if the switch is armed,
  /// flip the CPU clock and disarm. Returns the resulting speed.
  pub(crate) fn perform_speed_switch(&mut self) -> Speed {
    if self.key1_armed {
      self.speed = match self.speed {
        Speed::Normal => Speed::Double,
        Speed::Double => Speed::Normal,
      };
      self.key1_armed = false;
    }
    self.speed
  }

  /// One color from the CGB background palette RAM (BGR555), where
  /// `palette` selects and `id` (0-3) picks within it. Outside CGB
  /// mode there is no palette RAM, so callers must not reach here.
  pub(crate) fn bg_palette_color(&self, palette: u8, id: u8) -> u16 {
    Self::palette_color(&self.pal_bg, palette, id)
  }

  /// One color from the CGB object palette RAM. See
  /// [`Memory::bg_palette_color`].
  pub(crate) fn obj_palette_color(&self, palette: u8, id: u8) -> u16 {
    Self::palette_color(&self.pal_obj, palette, id)
  }

  fn palette_color(ram: &[u8; 64], palette: u8, id: u8) -> u16 {
    let base = (usize::from(palette & 0x07) * 8) + usize::from(id & 0x03) * 2;
    u16::from_le_bytes([ram[base], ram[base + 1]])
  }

  /// Mask applied to a requested VRAM bank index: 1 in CGB mode, 0 on
  /// DMG (which has one bank, so every request collapses to bank 0).
  fn cgb_bank_mask(&self) -> usize {
    usize::from(self.mode == SystemMode::Cgb)
  }

  /// Index into [`Memory::vram`] for an explicitly requested bank,
  /// gated to bank 0 outside CGB mode.
  fn vram_index(&self, bank: u8) -> usize {
    usize::from(bank & 0x01) & self.cgb_bank_mask()
  }

  /// Currently selected VRAM bank (VBK bit 0; bank 0 unless CGB mode
  /// with bank 1 selected).
  fn vram_bank(&self) -> &[u8; 0x2000] {
    &self.vram[self.vram_index(self.vbk)]
  }

  fn vram_bank_mut(&mut self) -> &mut [u8; 0x2000] {
    let index = self.vram_index(self.vbk);
    &mut self.vram[index]
  }

  /// Index of the WRAM bank mapped into $D000. SVBK selects banks 1-7;
  /// the value 0 selects bank 1 (Pan Docs $FF70: writing a value maps
  /// the corresponding bank to D000-DFFF, "except 0, which maps bank 1
  /// instead"). Outside CGB mode the hardware has a single $D000 bank,
  /// modelled as bank 1.
  fn wram_index(&self) -> usize {
    if self.mode == SystemMode::Cgb && self.svbk != 0 {
      usize::from(self.svbk & 0x07)
    } else {
      1
    }
  }

  /// Currently selected $D000-bank (SVBK; 0 selects 1, like the MBC
  /// bank-0 quirk; fixed bank 1 outside CGB mode).
  fn wram_bank(&self) -> &[u8; 0x1000] {
    &self.wram[self.wram_index()]
  }

  fn wram_bank_mut(&mut self) -> &mut [u8; 0x1000] {
    &mut self.wram[self.wram_index()]
  }

  /// A byte of VRAM ($8000-$9FFF), or of WRAM and its echo ($C000-$FDFF).
  /// The one decode the CPU's data reads share with `read`.
  #[inline(always)]
  #[allow(clippy::inline_always)] // Constant addresses fold at each call site.
  pub(crate) fn read_ram(&self, address: u16) -> u8 {
    if address < 0xA000 {
      self.vram_bank()[(address & 0x1FFF) as usize]
    } else if address & 0x1000 == 0 {
      // WRAM bank 0, and its echo at $E000-$EFFF
      self.wram[0][(address & 0x0FFF) as usize]
    } else {
      // WRAM selected bank (fixed bank 1 on DMG), and its echo (Echo RAM
      // mirrors $C000-$DDFF at $E000-$FDFF)
      self.wram_bank()[(address & 0x0FFF) as usize]
    }
  }

  /// `read` for the bus, whose addresses are never constants: one shared
  /// copy of the decoder instead of one per call site.
  #[inline(never)]
  pub(crate) fn read_dyn(&self, address: u16) -> u8 {
    self.read(address)
  }

  #[inline(always)]
  #[allow(clippy::inline_always)] // Constant addresses fold at each call site.
  pub fn read(&self, address: u16) -> u8 {
    match address {
      // VRAM (selected bank), WRAM and its echo
      0x8000..=0x9FFF | 0xC000..=0xFDFF => self.read_ram(address),

      // OAM (Object Attribute Memory)
      0xFE00..=0xFE9F => self.oam[(address & 0xFF) as usize],

      // Not usable: reads $00 on DMG while OAM is reachable (Pan Docs
      // "FEA0-FEFF range"; Gambatte oamdma busypushFEA1).
      0xFEA0..=0xFEFF if self.mode == SystemMode::Dmg => 0x00,

      // KEY1 ($FF4D): Pan Docs $FF4D ("FF4D — KEY1/SPD: Prepare speed
      // switch"): bit 7 is the read-only current speed, bit 0 the
      // read/write armed flag, bits 1-6 read 1. Unmapped ($FF) on DMG.
      0xFF4D => {
        if self.mode == SystemMode::Cgb {
          let speed = u8::from(self.speed == Speed::Double) << 7;
          0x7E | speed | u8::from(self.key1_armed)
        } else {
          0xFF
        }
      }

      // CGB banking registers: unread high bits read 1; unmapped
      // ($FF) on DMG hardware. Pan Docs $FF4F (VBK): "Only bit 0
      // matters, all other bits are ignored", and they read back as 1
      // — hence $FE. Pan Docs $FF70 (SVBK): bits 2-0 are the bank, the
      // other five are likewise ignored and read 1 — hence $F8.
      0xFF4F => {
        if self.mode == SystemMode::Cgb {
          0xFE | self.vbk
        } else {
          0xFF
        }
      }
      0xFF70 => {
        if self.mode == SystemMode::Cgb {
          0xF8 | self.svbk
        } else {
          0xFF
        }
      }
      // CGB palette specs: index + auto-increment flag; unmapped
      // ($FF) on DMG hardware. Pan Docs "FF68 — BGPI": bit 7 is the
      // auto-increment, bits 5-0 the address, and the register is 6
      // bits wide because palette RAM holds 64 bytes — 8 palettes x 4
      // colors x 2 bytes (Pan Docs "LCD Color Palettes"). Bit 6 is not
      // part of either field and reads 0.
      0xFF68 | 0xFF6A => {
        if self.mode == SystemMode::Cgb {
          if address == 0xFF68 {
            self.pal_bg_idx
          } else {
            self.pal_obj_idx
          }
        } else {
          0xFF
        }
      }
      0xFF69 | 0xFF6B => {
        // Pan Docs $FF69 (BGPD): the index is six bits because the
        // palette RAM is 64 bytes, and reads never advance it. While the PPU
        // reads palette RAM (mode 3), reads return $FF.
        if self.mode == SystemMode::Cgb && !self.ppu_locks.cram {
          let (ram, idx) = if address == 0xFF69 {
            (&self.pal_bg, self.pal_bg_idx)
          } else {
            (&self.pal_obj, self.pal_obj_idx)
          };
          ram[usize::from(idx & 0x3F)]
        } else {
          0xFF
        }
      }

      // RP ($FF56): Pan Docs "FF56 — RP (CGB Mode only): Infrared
      // communications port": bit 0 is the LED (emitting), bit 1 the
      // read-only receiver ("0 = Receiving IR signal, 1 = Normal") —
      // hence the hardwired high, this build has no IR peer to see a
      // signal from — and bits 7-6 are the read-enable echo. Unmapped
      // ($FF) on DMG.
      0xFF56 => {
        if self.cgb() {
          self.io[0x56] | 0x02
        } else {
          0xFF
        }
      }

      // Interrupt Flags ($FF0F): bits 5–7 are hardwired 1 (Pan Docs "Interrupt
      // Flags"; the lower 5 bits hold the request flags). Mask accordingly.
      0xFF0F => (self.io[0x0F] & 0x1F) | 0xE0,
      // STAT ($FF41): bit 7 is unused and always reads 1 (Pan Docs
      // $FF41; Mooneye acceptance/bits/unused_hwio-GS writes $00 and
      // expects bit 7 set). The PPU composes the low bits each tick;
      // only the read-back is forced here, so stored enables survive.
      0xFF41 => self.io[0x41] | 0x80,
      // CGB-only registers with read-back (Pan Docs "CGB Registers").
      // OPRI ($FF6C): bit 0 is the object priority mode, read/write.
      // Bits 1-7 are not described; they read 1, as the other CGB flag
      // registers do (VBK, KEY1), hence $FE.
      0xFF6C => {
        if self.cgb() {
          0xFE | self.io[0x6C]
        } else {
          0xFF
        }
      }
      // Undocumented CGB registers (Pan Docs "CGB Registers"). FF72 and
      // FF73 are fully read/write in CGB mode. FF74 is fully read/write
      // in CGB mode and locked at $FF otherwise. Initial value $00.
      0xFF72..=0xFF74 => {
        if self.cgb() {
          self.io[(address & 0x7F) as usize]
        } else {
          0xFF
        }
      }
      // FF75 (undocumented): bits 4-6 are read/write; the other bits
      // read 1.
      0xFF75 => {
        if self.cgb() {
          (self.io[0x75] & 0x70) | 0x8F
        } else {
          0xFF
        }
      }
      // Unused HWIO: no storage on hardware, reads $FF (Mooneye
      // acceptance/bits/unused_hwio-GS, verified on DMG/MGB/SGB/SGB2:
      // writes $00 and $FF to each address and expects $FF back both
      // times). Listed explicitly so a future register cannot silently
      // fall into $FF. In-range CGB-only registers ($FF4D/$FF4F/
      // $FF51-$FF56/$FF68-$FF6C/$FF70/$FF72-$FF75) are handled above and
      // already read $FF outside CGB mode. $FF76/$FF77 (PCM) are served
      // by the bus on CGB; they are listed here for direct reads.
      0xFF03
      | 0xFF08..=0xFF0E
      | 0xFF15
      | 0xFF1F
      | 0xFF27..=0xFF29
      | 0xFF4C
      | 0xFF4E
      | 0xFF50
      | 0xFF57..=0xFF67
      | 0xFF6D..=0xFF6F
      | 0xFF71
      | 0xFF76..=0xFF7F => 0xFF,
      // Miscellaneous I/O registers
      0xFF00..=0xFF7F => self.io[(address & 0x7F) as usize],

      // HRAM
      0xFF80..=0xFFFE => self.hram[(address & 0x7F) as usize],

      // Interrupt Enable register
      0xFFFF => self.ie,

      // Not usable; unmapped cartridge/device ranges never reach
      // here. Reads return $FF.
      _ => 0xFF,
    }
  }

  #[inline(always)]
  #[allow(clippy::inline_always)] // Constant addresses fold at each call site.
  pub fn write(&mut self, address: u16, value: u8) {
    match address {
      // VRAM (selected bank)
      0x8000..=0x9FFF => {
        self.vram_bank_mut()[(address & 0x1FFF) as usize] = value;
      }

      // WRAM Bank 0
      0xC000..=0xCFFF => {
        self.wram[0][(address & 0x0FFF) as usize] = value;
      }

      // WRAM selected bank (fixed bank 1 on DMG)
      0xD000..=0xDFFF => {
        self.wram_bank_mut()[(address & 0x0FFF) as usize] = value;
      }

      // Echo RAM (mirror of 0xC000-0xDDFF)
      0xE000..=0xFDFF => {
        self.write(address - 0x2000, value);
      }

      // OAM (Object Attribute Memory)
      0xFE00..=0xFE9F => {
        self.oam[(address & 0xFF) as usize] = value;
      }

      // KEY1: Pan Docs $FF4D: only bit 0 (switch armed) is writable;
      // the speed bit is read-only, and "the actual speed switch is
      // performed by executing a `stop` instruction" — the STOP
      // handshake below, never a write.
      0xFF4D => {
        if self.mode == SystemMode::Cgb {
          self.key1_armed = value & 0x01 != 0;
        }
      }

      // CGB banking registers (masked; ignored outside CGB mode).
      // Pan Docs $FF4F: only bit 0 matters, so the VRAM-bank width is
      // masked silently — a written $FF banks in 1, the rest is dropped.
      // Pan Docs $FF70: bits 2-0 only, same treatment for the WRAM
      // bank. Both writes are ignored entirely on DMG hardware.
      0xFF4F => {
        if self.mode == SystemMode::Cgb {
          self.vbk = value & 0x01;
        }
      }
      0xFF70 => {
        if self.mode == SystemMode::Cgb {
          self.svbk = value & 0x07;
        }
      }
      // CGB palette specs (index bits 0-5 kept, auto-increment bit 7
      // kept, bit 6 cleared on write so it reads 0) and data. The index
      // auto-increments after data *writes* only — Pan Docs $FF69:
      // "Reads, however, never trigger auto-increment" (pinned by
      // `palette_reads_do_not_advance_index`). Ignored outside CGB mode.
      0xFF68 | 0xFF6A => {
        if self.mode == SystemMode::Cgb {
          let slot = if address == 0xFF68 {
            &mut self.pal_bg_idx
          } else {
            &mut self.pal_obj_idx
          };
          *slot = value & 0xBF;
        }
      }
      0xFF69 | 0xFF6B => {
        if self.mode == SystemMode::Cgb {
          let (ram, idx) = if address == 0xFF69 {
            (&mut self.pal_bg, &mut self.pal_bg_idx)
          } else {
            (&mut self.pal_obj, &mut self.pal_obj_idx)
          };
          // Mode 3 drops the write, but the index still advances (Pan Docs
          // "Palettes": the index is incremented "even if the write fails").
          if !self.ppu_locks.cram {
            ram[usize::from(*idx & 0x3F)] = value;
          }
          if *idx & 0x80 != 0 {
            // Auto-increment wraps the 6-bit address but keeps bit 7,
            // so the auto-increment flag survives the wrap: Pan Docs
            // $FF69: the address "is automatically incremented
            // (wrapping around from 63 back to 0)".
            *idx = (*idx & 0x80) | ((*idx + 1) & 0x3F);
          }
        }
      }

      // Miscellaneous I/O registers
      0xFF00..=0xFF7F => {
        if address == 0xFF50 {
          // Boot ROM disable (no boot ROM implemented; ignore).
        } else {
          self.io[(address & 0x7F) as usize] = value;
        }
      }

      // HRAM
      0xFF80..=0xFFFE => {
        self.hram[(address & 0x7F) as usize] = value;
      }

      // Interrupt Enable register: stored verbatim. Only bits 0-4 are
      // interrupt lines, but the high bits are real storage: Mooneye
      // acceptance/bits/unused_hwio-GS writes $E0 to IE and expects
      // it back (DMG/MGB/SGB/SGB2). The CPU's pending checks mask to
      // the five lines (`irq_pending`), so stored high bits can never
      // alias as a request against IF's hardwired-1 upper bits.
      0xFFFF => {
        self.ie = value;
      }

      // Not usable (writes ignored); unmapped cartridge/device
      // ranges never reach here.
      _ => {}
    }
  }
}

impl Memory {
  /// `write` for the bus, whose addresses are never constants: one shared
  /// copy of the decoder instead of one per call site.
  #[inline(never)]
  pub(crate) fn write_dyn(&mut self, address: u16, value: u8) {
    self.write(address, value);
  }
}

impl Memory {
  /// IE, read without a bus access. The micro-op executor's interrupt checks
  /// use it; the legacy path reads IE through the bus.
  pub(crate) fn interrupt_enable(&self) -> u8 {
    self.ie
  }

  /// IF, read without a bus access (see [`Memory::interrupt_enable`]).
  pub(crate) fn interrupt_flags(&self) -> u8 {
    self.io[0x0F]
  }

  /// Clear IF bits when an interrupt is dispatched.
  pub(crate) fn acknowledge_interrupt(&mut self, bits: u8) {
    self.io[0x0F] &= !bits;
  }
}

#[cfg(test)]
impl Memory {
  /// Clear IF. Tests only; the HALT path observes IF through the map.
  pub(crate) fn clear_interrupts(&mut self) {
    self.io[0x0F] = 0;
  }

  /// Test fixture: write one VRAM byte at `bank`/`offset`, selecting
  /// the bank through VBK so the fixture goes through the real memory
  /// map (and therefore exercises banking) instead of reaching past
  /// [`Memory::read`] / [`Memory::write`]. Test builds only.
  pub(crate) fn poke_vram(&mut self, bank: u8, offset: usize, value: u8) {
    let offset =
      u16::try_from(offset).expect("VRAM offset fits 16 bits (0-8191)");
    debug_assert!(offset < 0x2000);
    let previous = self.read(reg::VBK);
    self.write(reg::VBK, bank);
    self.write(0x8000 + offset, value);
    self.write(reg::VBK, previous);
  }

  /// Test fixture: set one CGB palette color (BGR555), background or
  /// object, through BCPS/BCPD rather than the palette array.
  pub(crate) fn poke_palette(
    &mut self,
    background: bool,
    palette: u8,
    id: u8,
    color: u16,
  ) {
    let (spec, data) = if background {
      (reg::BCPS, reg::BCPD)
    } else {
      (reg::OCPS, reg::OCPD)
    };
    // Bit 7 arms auto-increment so the two data writes land on
    // consecutive bytes, as a game would do it.
    self.write(spec, (palette * 8 + id * 2) | 0x80);
    let bytes = color.to_le_bytes();
    self.write(data, bytes[0]);
    self.write(data, bytes[1]);
  }
}

// ---------------------------------------------------------------------------
// Snapshot / restore
// ---------------------------------------------------------------------------

impl Memory {
  /// Snapshot all of RAM and the I/O register file, plus the banking and
  /// clock state that decides where the next access lands.
  ///
  /// The two RAM blocks are flattened: `[[u8; N]; BANKS]` is laid out
  /// contiguously, so one `Box<[u8]>` holds it and `fixed` can split it
  /// back into banks on restore. serde also stops at 32-element arrays,
  /// which a bank block exceeds by two orders of magnitude.
  ///
  /// `speed` and `mode` are carried as their real enums: both are
  /// copy-semantics values, so `Copy` makes the snapshot `Clone`, and
  /// serde derives from that for free.
  pub(crate) fn snapshot(&self) -> MemorySaveState {
    MemorySaveState {
      vram: self.vram.iter().flatten().copied().collect(),
      wram: self.wram.iter().flatten().copied().collect(),
      vbk: self.vbk,
      svbk: self.svbk,
      pal_bg: self.pal_bg.into(),
      pal_obj: self.pal_obj.into(),
      pal_bg_idx: self.pal_bg_idx,
      pal_obj_idx: self.pal_obj_idx,
      key1_armed: self.key1_armed,
      speed: self.speed,
      mode: self.mode,
      oam: self.oam.into(),
      io: self.io.into(),
      hram: self.hram.into(),
      ie: self.ie,
      hdma: self.hdma.snapshot(),
      oam_dma: self.oam_dma,
      ppu_locks: self.ppu_locks,
      oam_bug_row: self.oam_bug_row,
    }
  }

  /// Check a snapshot against this memory before any of it is applied:
  /// every block must be the size this memory allocates, and the bank
  /// selects must be in range. On failure, returns
  /// [`SaveStateError::Invalid`] with the offending field's name.
  pub(crate) fn check_snapshot(
    &self,
    state: &MemorySaveState,
  ) -> Result<(), SaveStateError> {
    if state.vram.len() != 2 * 0x2000 {
      return Err(SaveStateError::Invalid {
        field: "memory.vram",
      });
    }
    if state.wram.len() != 8 * 0x1000 {
      return Err(SaveStateError::Invalid {
        field: "memory.wram",
      });
    }
    if state.pal_bg.len() != self.pal_bg.len() {
      return Err(SaveStateError::Invalid {
        field: "memory.pal_bg",
      });
    }
    if state.pal_obj.len() != self.pal_obj.len() {
      return Err(SaveStateError::Invalid {
        field: "memory.pal_obj",
      });
    }
    if state.oam.len() != self.oam.len() {
      return Err(SaveStateError::Invalid {
        field: "memory.oam",
      });
    }
    if state.io.len() != self.io.len() {
      return Err(SaveStateError::Invalid { field: "memory.io" });
    }
    if state.hram.len() != self.hram.len() {
      return Err(SaveStateError::Invalid {
        field: "memory.hram",
      });
    }
    if state.oam_dma.next > 160 {
      return Err(SaveStateError::Invalid {
        field: "memory.oam_dma",
      });
    }
    // SVBK selects WRAM banks 1-7 (`value & 0x07`), so 0 is the only other
    // legal value below 8.
    if state.svbk > 7 {
      return Err(SaveStateError::Invalid {
        field: "memory.svbk",
      });
    }
    // A running HBlank transfer has a block left, of at most 128 in all.
    let hdma = &state.hdma;
    if (hdma.active || hdma.hblank_pending)
      && (hdma.blocks_remaining == 0
        || u16::from(hdma.blocks_done) + u16::from(hdma.blocks_remaining) > 128)
    {
      return Err(SaveStateError::Invalid {
        field: "memory.hdma",
      });
    }
    // Mode 2 scans OAM as 20 rows of eight bytes.
    if state.oam_bug_row.is_some_and(|row| row >= 20) {
      return Err(SaveStateError::Invalid {
        field: "memory.oam_bug_row",
      });
    }
    Ok(())
  }

  /// Restore RAM and the I/O registers. [`Memory::check_snapshot`] must
  /// have passed for `state`.
  pub(crate) fn restore(&mut self, state: &MemorySaveState) {
    assert_eq!(state.vram.len(), 2 * 0x2000, "VRAM snapshot is 2 x 8 KiB");
    assert_eq!(state.wram.len(), 8 * 0x1000, "WRAM snapshot is 8 x 4 KiB");
    // as_chunks yields (banks, remainder); the asserts above fix the lengths,
    // so the remainder is always empty and the destructure can name it _.
    let (banks, _) = state.vram.as_chunks::<0x2000>();
    for (bank, chunk) in banks.iter().enumerate() {
      self.vram[bank].copy_from_slice(chunk);
    }
    let (banks, _) = state.wram.as_chunks::<0x1000>();
    for (bank, chunk) in banks.iter().enumerate() {
      self.wram[bank].copy_from_slice(chunk);
    }
    self.vbk = state.vbk;
    self.svbk = state.svbk;
    self.pal_bg.copy_from_slice(&state.pal_bg);
    self.pal_obj.copy_from_slice(&state.pal_obj);
    self.pal_bg_idx = state.pal_bg_idx;
    self.pal_obj_idx = state.pal_obj_idx;
    self.key1_armed = state.key1_armed;
    self.speed = state.speed;
    self.mode = state.mode;
    self.oam.copy_from_slice(&state.oam);
    self.io.copy_from_slice(&state.io);
    self.hram.copy_from_slice(&state.hram);
    self.ie = state.ie;
    self.hdma.restore(&state.hdma);
    self.oam_dma = state.oam_dma;
    self.ppu_locks = state.ppu_locks;
    self.oam_bug_row = state.oam_bug_row;
  }
}

impl Hdma {
  /// Snapshot the DMA bookkeeping: bases, block counters, and the latched
  /// `HBlank` request the engine has not drained yet.
  pub(crate) fn snapshot(&self) -> HdmaSaveState {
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
  pub(crate) fn restore(&mut self, state: &HdmaSaveState) {
    self.src = state.src;
    self.dst = state.dst;
    self.blocks_done = state.blocks_done;
    self.blocks_remaining = state.blocks_remaining;
    self.active = state.active;
    self.terminated = state.terminated;
    self.hblank_pending = state.hblank_pending;
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn cgb() -> Memory {
    Memory::new_in_mode(SystemMode::Cgb)
  }

  #[test]
  fn check_snapshot_accepts_own_state_and_rejects_bad_fields() {
    let mem = cgb();
    assert!(mem.check_snapshot(&mem.snapshot()).is_ok());

    let mut bad = mem.snapshot();
    bad.svbk = 8;
    assert!(matches!(
      mem.check_snapshot(&bad),
      Err(SaveStateError::Invalid {
        field: "memory.svbk"
      })
    ));

    let mut bad = mem.snapshot();
    bad.pal_bg = vec![0; 3].into_boxed_slice();
    assert!(matches!(
      mem.check_snapshot(&bad),
      Err(SaveStateError::Invalid {
        field: "memory.pal_bg"
      })
    ));

    let mut bad = mem.snapshot();
    bad.oam_bug_row = Some(20);
    assert!(matches!(
      mem.check_snapshot(&bad),
      Err(SaveStateError::Invalid {
        field: "memory.oam_bug_row"
      })
    ));

    // A transfer that is running with no block left.
    let mut bad = mem.snapshot();
    bad.hdma.active = true;
    assert!(matches!(
      mem.check_snapshot(&bad),
      Err(SaveStateError::Invalid {
        field: "memory.hdma"
      })
    ));
  }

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
  fn dmg_ignores_banking_registers() {
    let mut mem = Memory::new();
    mem.write(0xFF4F, 0x01);
    mem.write(0xFF70, 0x07);
    // Unmapped on DMG hardware: reads $FF, banking unaffected.
    assert_eq!(mem.read(0xFF4F), 0xFF);
    assert_eq!(mem.read(0xFF70), 0xFF);
    mem.write(0x8000, 0x42);
    mem.write(0xD000, 0x24);
    assert_eq!(mem.read(0x8000), 0x42);
    assert_eq!(mem.read(0xD000), 0x24);
  }

  /// Post-boot hardware defaults (Pan Docs "Power Up Sequence"
  /// "Hardware registers", at PC=$0100): the boot ROM leaves the LCD on,
  /// and reads back IF with the VBLANK flag set (upper bits hardwired 1).
  /// Starting with LCDC=$00 instead would leave the PPU permanently
  /// frozen under the LCD-off gate, hanging boot — Crystal black-screens
  /// in `Init.wait`'s LY poll.
  #[test]
  fn boot_leaves_lcd_on_and_vblank_pending() {
    let mem = Memory::new();
    assert_eq!(mem.read(reg::LCDC), 0x91);
    assert_eq!(mem.read(reg::LY), 0);
    // Bit 0 is VBlank pending; bits 5-7 read 1 on hardware.
    assert_eq!(mem.read(0xFF0F), 0xE1);
  }

  #[test]
  fn vram_banks_are_isolated() {
    let mut mem = cgb();
    mem.write(0x8000, 0xAA); // bank 0
    mem.write(0xFF4F, 0x01);
    assert_eq!(mem.read(0x8000), 0x00); // bank 1 starts zeroed
    mem.write(0x8000, 0x55);
    mem.write(0xFF4F, 0x00);
    assert_eq!(mem.read(0x8000), 0xAA);
    mem.write(0xFF4F, 0x01);
    assert_eq!(mem.read(0x8000), 0x55);
  }

  #[test]
  fn vbk_masks_and_reads_back() {
    let mut mem = cgb();
    mem.write(0xFF4F, 0xFF);
    assert_eq!(mem.read(0xFF4F), 0xFF); // 0xFE | 1
    mem.write(0xFF4F, 0x00);
    assert_eq!(mem.read(0xFF4F), 0xFE);
  }

  #[test]
  fn svbk_selects_banks_1_to_7() {
    let mut mem = cgb();
    for bank in 1..=7u8 {
      mem.write(0xFF70, bank);
      mem.write(0xD000, 0x10 + bank);
    }
    for bank in 1..=7u8 {
      mem.write(0xFF70, bank);
      assert_eq!(mem.read(0xD000), 0x10 + bank, "bank {bank}");
    }
    // Bank 0 is fixed regardless of SVBK.
    mem.write(0xFF70, 0x05);
    mem.write(0xC000, 0x77);
    mem.write(0xFF70, 0x02);
    assert_eq!(mem.read(0xC000), 0x77);
  }

  #[test]
  fn svbk_zero_selects_bank_1() {
    let mut mem = cgb();
    mem.write(0xFF70, 0x00);
    mem.write(0xD000, 0x42);
    mem.write(0xFF70, 0x01);
    assert_eq!(mem.read(0xD000), 0x42);
  }

  #[test]
  fn svbk_read_mask() {
    let mut mem = cgb();
    mem.write(0xFF70, 0xFF);
    assert_eq!(mem.read(0xFF70), 0xFF); // 0xF8 | 7
    mem.write(0xFF70, 0x02);
    assert_eq!(mem.read(0xFF70), 0xFA);
  }

  #[test]
  fn echo_mirrors_banked_wram() {
    let mut mem = cgb();
    mem.write(0xFF70, 0x03);
    mem.write(0xD010, 0x5A);
    assert_eq!(mem.read(0xF010), 0x5A); // echo of bank 3
    mem.write(0xFF70, 0x04);
    assert_eq!(mem.read(0xF010), 0x00); // bank 4 is separate
  }

  #[test]
  fn palette_regs_ignored_in_dmg() {
    let mut mem = Memory::new();
    mem.write(0xFF68, 0x80);
    mem.write(0xFF69, 0x1F);
    assert_eq!(mem.read(0xFF68), 0xFF);
    assert_eq!(mem.read(0xFF69), 0xFF);
    assert_eq!(mem.read(0xFF6A), 0xFF);
    assert_eq!(mem.read(0xFF6B), 0xFF);
  }

  #[test]
  fn palette_spec_mask_and_data_round_trip() {
    let mut mem = cgb();
    mem.write(0xFF68, 0xFF); // index 0x3F, auto-inc on, bit 6 cleared
    assert_eq!(mem.read(0xFF68), 0xBF);
    mem.write(0xFF69, 0x1F);
    mem.write(0xFF69, 0x03);
    // Auto-incremented twice: index now 0x81.
    assert_eq!(mem.read(0xFF68), 0x81);
    // Disable auto-inc, rewind, read back the two bytes
    // (written at 0x3F then, after wrap, 0x00).
    mem.write(0xFF68, 0x3F);
    assert_eq!(mem.read(0xFF69), 0x1F);
    mem.write(0xFF68, 0x00);
    assert_eq!(mem.read(0xFF69), 0x03);
  }

  #[test]
  fn palette_reads_do_not_advance_index() {
    let mut mem = cgb();
    mem.write(0xFF68, 0x80); // auto-inc on, index 0
    mem.write(0xFF69, 0xAA);
    // Write advanced to 1; reads leave it there.
    assert_eq!(mem.read(0xFF68), 0x81);
    let _ = mem.read(0xFF69);
    let _ = mem.read(0xFF69);
    assert_eq!(mem.read(0xFF68), 0x81);
  }

  #[test]
  fn key1_unmapped_in_dmg() {
    let mut mem = Memory::new();
    mem.write(0xFF4D, 0x01);
    assert_eq!(mem.read(0xFF4D), 0xFF);
    // The handshake can never fire without an armed KEY1.
    assert_eq!(mem.perform_speed_switch(), Speed::Normal);
  }

  #[test]
  fn key1_arm_and_switch() {
    let mut mem = cgb();
    // Bits 1-6 read 1; speed bit 7 clear while normal; bit 0 = armed.
    assert_eq!(mem.read(0xFF4D), 0x7E);
    mem.write(0xFF4D, 0xFF); // only bit 0 is writable
    assert_eq!(mem.read(0xFF4D), 0x7F);
    // Handshake flips the clock and disarms automatically.
    assert_eq!(mem.perform_speed_switch(), Speed::Double);
    assert_eq!(mem.read(0xFF4D), 0xFE);
    // Disarmed now: another handshake is a no-op.
    assert_eq!(mem.perform_speed_switch(), Speed::Double);
  }

  #[test]
  fn key1_switches_back_to_normal() {
    let mut mem = cgb();
    mem.write(0xFF4D, 0x01);
    mem.perform_speed_switch();
    mem.write(0xFF4D, 0x01);
    assert_eq!(mem.perform_speed_switch(), Speed::Normal);
    assert_eq!(mem.read(0xFF4D), 0x7E);
  }

  #[test]
  fn opri_bit0_reads_back_in_cgb_mode() {
    let mut mem = cgb();
    assert_eq!(mem.read(0xFF6C), 0xFE); // bit 0 starts clear, rest read 1
    mem.write(0xFF6C, 0x01);
    assert_eq!(mem.read(0xFF6C), 0xFF);
    mem.write(0xFF6C, 0x00);
    assert_eq!(mem.read(0xFF6C), 0xFE);
  }

  #[test]
  fn undocumented_cgb_regs_read_back_in_cgb_mode() {
    let mut mem = cgb();
    for addr in [0xFF72, 0xFF73, 0xFF74] {
      assert_eq!(mem.read(addr), 0x00, "{addr:#06X} initial"); // Pan Docs: $00
      mem.write(addr, 0xA5);
      assert_eq!(mem.read(addr), 0xA5, "{addr:#06X}");
      mem.write(addr, 0xFF);
      assert_eq!(mem.read(addr), 0xFF, "{addr:#06X}");
    }
    // Still unmapped in CGB mode.
    assert_eq!(mem.read(0xFF71), 0xFF);
    assert_eq!(mem.read(0xFF6D), 0xFF);
  }

  #[test]
  fn ff75_bits_4_to_6_read_back_others_read_one() {
    let mut mem = cgb();
    assert_eq!(mem.read(0xFF75), 0x8F); // bits 4-6 start clear
    mem.write(0xFF75, 0xFF);
    assert_eq!(mem.read(0xFF75), 0xFF);
    // Bits outside 4-6 are not stored, so writing them changes nothing.
    mem.write(0xFF75, 0x0F);
    assert_eq!(mem.read(0xFF75), 0x8F);
    mem.write(0xFF75, 0x50);
    assert_eq!(mem.read(0xFF75), 0xDF); // 0x50 | 0x8F
  }

  #[test]
  fn ff74_reads_ff_outside_cgb_mode() {
    let mut mem = Memory::new();
    mem.write(0xFF74, 0x5A);
    assert_eq!(mem.read(0xFF74), 0xFF);
    let mut mem = cgb();
    mem.write(0xFF74, 0x5A);
    assert_eq!(mem.read(0xFF74), 0x5A);
  }

  #[test]
  fn opri_and_undocumented_cgb_regs_read_ff_on_dmg() {
    let mut mem = Memory::new();
    for addr in [0xFF6C, 0xFF72, 0xFF73, 0xFF74, 0xFF75] {
      mem.write(addr, 0x5A);
      assert_eq!(mem.read(addr), 0xFF, "{addr:#06X}");
    }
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
  fn blocks_bus(&self) -> bool {
    self.active && (self.delay == 0 || self.restarted)
  }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct MemorySaveState {
  /// Both VRAM banks, flattened (2 x 8192 bytes).
  vram: Box<[u8]>,
  /// All eight WRAM banks, flattened (8 x 4096 bytes).
  wram: Box<[u8]>,
  vbk: u8,
  svbk: u8,
  pal_bg: Box<[u8]>,
  pal_obj: Box<[u8]>,
  pal_bg_idx: u8,
  pal_obj_idx: u8,
  key1_armed: bool,
  speed: Speed,
  mode: SystemMode,
  oam: Box<[u8]>,
  io: Box<[u8]>,
  hram: Box<[u8]>,
  ie: u8,
  hdma: HdmaSaveState,
  oam_dma: OamDma,
  ppu_locks: PpuLocks,
  oam_bug_row: Option<u8>,
}

/// Which CPU accesses the PPU blocks. Reads and writes are locked over
/// slightly different dots (Mooneye `lcdon_timing` and `lcdon_write_timing`).
#[derive(
  Clone,
  Copy,
  Debug,
  Default,
  PartialEq,
  Eq,
  serde::Serialize,
  serde::Deserialize,
)]
pub(crate) struct PpuLocks {
  pub oam_read: bool,
  pub oam_write: bool,
  pub vram_read: bool,
  pub vram_write: bool,
  /// Palette RAM, on both reads and writes. Not saved: the PPU sets it on every
  /// tick, and leaving it out keeps the save-state layout that older states use.
  #[serde(skip)]
  pub cram: bool,
}
