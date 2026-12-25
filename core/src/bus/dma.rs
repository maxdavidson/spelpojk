//! The DMA transfers' bytes: OAM DMA ($FF46) and VRAM DMA ($FF51-$FF55), and
//! what the CPU sees on the bus while an OAM DMA holds it. The controllers'
//! state is in `memory/dma.rs`.

use super::Bus;
use crate::memory::reg;

impl Bus<'_> {
  /// OAM DMA ($FF46): starts a 160-M-cycle transfer. Its bytes are copied
  /// one per M-cycle by `oam_dma_tick`, which the engine calls as M-cycles
  /// complete. A write restarts the transfer. Reads of $FF46 return the last
  /// value written (Mooneye acceptance/oam_dma/reg_read).
  pub(super) fn oam_dma(&mut self, page: u8) {
    self.dev.mem.start_oam_dma(page);
    self.dev.mem.write(reg::OAM_DMA, page);
  }

  /// Copy the next byte of a running OAM DMA transfer. Its source is read
  /// with `read_device`, which the transfer's own bus lockout does not apply to.
  #[inline]
  pub(super) fn oam_dma_tick(&mut self) {
    if !self.dev.mem.oam_dma_running() {
      return;
    }
    if let Some((source, index)) = self.dev.mem.oam_dma_next() {
      // A CPU write on the source bus replaces the source byte. WRAM drives
      // the bus at the same time, and the two AND together (Gambatte oamdma
      // srcC000 busypush).
      let byte = match self.dev.mem.take_oam_dma_bus() {
        Some(cpu) if source >= 0xC000 && !self.dev.mem.cgb() => {
          cpu & self.read_device(source)
        }
        Some(cpu) => cpu,
        None => self.dma_source_byte(source),
      };
      self.dev.mem.set_oam(index, byte);
      self.dev.mem.oam_dma_record(byte);
    }
  }

  /// What a CPU read sees while an OAM DMA runs (Pan Docs "OAM DMA bus
  /// conflicts"). OAM reads give $FF. I/O, HRAM and IE are always reachable.
  /// On the same bus as the transfer's source, the CPU gets the byte being
  /// copied; on the other bus it reads normally. `None` means a normal read.
  pub(super) fn dma_conflict(&self, address: u16, write: bool) -> Option<u8> {
    if let Some(byte) = self.ppu_lock(address, write) {
      return Some(byte);
    }
    if !self.dev.mem.oam_dma_active() || (0xFF00..=0xFFFF).contains(&address) {
      return None;
    }
    if (0xFE00..=0xFEFF).contains(&address) {
      return Some(0xFF);
    }
    if self.same_bus_as_dma(address) {
      // The CPU gets the byte the transfer reads in this M-cycle (Gambatte
      // oamdma busypop/busyread), or the last one while a restarted
      // transfer waits out its start delay.
      Some(
        self
          .dev
          .mem
          .oam_dma_reading()
          .map_or(self.dev.mem.oam_dma_last(), |source| {
            self.dma_source_byte(source)
          }),
      )
    } else {
      None
    }
  }

  /// Whether `address` is on the bus the OAM DMA reads from: video RAM, or
  /// the cartridge with WRAM. On CGB WRAM has a bus of its own.
  pub(super) fn same_bus_as_dma(&self, address: u16) -> bool {
    let cgb = self.dev.mem.cgb();
    let bus_of = |a: u16| match a {
      0x8000..=0x9FFF => 1,
      0xC000..=0xFDFF if cgb => 2,
      _ => 0,
    };
    bus_of(address) == self.dma_bus()
  }

  /// On CGB, while a DMA from the cartridge bus holds it, WRAM reads at
  /// $D000-$DFFF come from bank 0 and writes at $C000-$CFFF land in the
  /// switchable bank (Gambatte oamdma busypopDFFF, busypushC001).
  pub(super) fn dma_wram_address(&self, address: u16, write: bool) -> u16 {
    let range = if write {
      0xC000..=0xCFFF
    } else {
      0xD000..=0xDFFF
    };
    if self.dev.mem.cgb()
      && self.dev.mem.oam_dma_active()
      && self.dma_bus() == 0
      && range.contains(&address)
    {
      address ^ 0x1000
    } else {
      address
    }
  }

  /// The bus the OAM DMA reads from. On CGB a source from $E000 up is on
  /// the cartridge bus, not an echo of WRAM.
  fn dma_bus(&self) -> u8 {
    match self.dev.mem.oam_dma_page() {
      0x80..=0x9F => 1,
      0xC0..=0xDF if self.dev.mem.cgb() => 2,
      _ => 0,
    }
  }

  /// What the DMA reads at `source`: on CGB nothing answers from $E000 up.
  fn dma_source_byte(&self, source: u16) -> u8 {
    if self.dev.mem.cgb() && source >= 0xE000 {
      0xFF
    } else {
      self.read_device(source)
    }
  }

  /// HDMA length/mode/start ($FF55). Lower seven bits set the transfer
  /// length in sixteen-byte blocks (`(value & 0x7F) + 1`); bit 7 selects
  /// the mode. A write begins the transfer:
  ///
  /// - GDMA (bit 7 = 0) copies every block at once, CPU halted until done;
  ///   this model runs it synchronously here.
  /// - `HBlank` DMA (bit 7 = 1) paces one block into each visible-line
  ///   `HBlank`; the engine drains those blocks (it alone sees the bus).
  ///
  /// Writing bit 7 = 0 to a running `HBlank` transfer terminates it.
  pub(super) fn hdma_write(&mut self, value: u8) {
    let hblank = value & 0x80 != 0;
    // Stop a running HBlank transfer by clearing bit 7 (Pan Docs).
    if self.dev.mem.hdma_active() && !hblank {
      self.dev.mem.terminate();
      return;
    }
    if hblank {
      let blocks = (value & 0x7F) + 1;
      self.dev.mem.start_hblank(blocks);
      return;
    }
    // GDMA: synchronous full copy, CPU halted until complete. The source
    // is read through the bus so ROM/VRAM/WRAM/SRAM all work.
    let src = self.dev.mem.hdma_src();
    let dst = self.dev.mem.hdma_dst();
    let len = (u16::from(value & 0x7F) + 1).wrapping_mul(16);
    self.dev.mem.add_dma_stall(u32::from(value & 0x7F) + 1);
    let mut copied = 0;
    for j in 0..len {
      // Overflow past VRAM stops the transfer early (Pan Docs).
      if dst.wrapping_add(j) >= 0xA000 {
        break;
      }
      let byte = self.read(src.wrapping_add(j));
      self.dev.mem.write(dst.wrapping_add(j), byte);
      copied += 1;
    }
    self.dev.mem.finish_gdma(copied);
  }

  /// Copy one `HBlank` DMA block when the PPU has entered `HBlank`. The copy runs
  /// through the bus so the source may be ROM or SRAM, which `Memory` alone
  /// cannot reach. Advancing by one block per drain lets a multi-block run copy
  /// contiguous regions rather than overwriting the same sixteen bytes. Overflow
  /// past VRAM stops the transfer early (Pan Docs).
  #[inline]
  pub(crate) fn drain_hdma_block(&mut self) {
    if !self.dev.mem.hdma_hblank_pending() {
      return;
    }
    self.dev.mem.clear_hdma_hblank_pending();
    let (src, dst) = self.dev.mem.hdma_block();
    if dst.wrapping_add(16) > 0xA000 {
      self.dev.mem.finish_gdma(0);
      return;
    }
    for j in 0..16u16 {
      let byte = self.read(src.wrapping_add(j));
      self.dev.mem.write(dst.wrapping_add(j), byte);
    }
    self.dev.mem.add_dma_stall(1);
    self.dev.mem.advance_hdma_block();
  }
}
