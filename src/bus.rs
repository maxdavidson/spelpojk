//! System bus: the single address map routing CPU accesses to devices.
//!
//! Memory Map (DMG):
//! 0x0000-0x3FFF: ROM Bank 0 (16 KiB, fixed)
//! 0x4000-0x7FFF: ROM Bank 1-N (16 KiB, switchable via mapper)
//! 0x8000-0x9FFF: VRAM (8 KiB, Video RAM)
//! 0xA000-0xBFFF: External RAM (8 KiB, in cartridge, switchable)
//! 0xC000-0xCFFF: WRAM Bank 0 (4 KiB, Work RAM)
//! 0xD000-0xDFFF: WRAM Bank 1 (4 KiB, fixed)
//! 0xE000-0xFDFF: Echo RAM (mirror of 0xC000-0xDDFF)
//! 0xFE00-0xFE9F: OAM (Object Attribute Memory, 160 bytes)
//! 0xFEA0-0xFEFF: Not usable (returns 0xFF)
//! 0xFF00-0xFF7F: I/O Registers (128 bytes)
//! 0xFF80-0xFFFE: HRAM (High RAM, 127 bytes)
//! 0xFFFF: IE Register (Interrupt Enable)
use crate::apu::APU;
use crate::cartridge::Cartridge;
use crate::joypad::Joypad;
use crate::mem::{Memory, reg};
use crate::serial::Serial;
use crate::timer::Timer;

/// Borrowed view of every addressable device, threaded through CPU
/// execution. Built fresh for each phase from the engine's owned
/// devices; never stored.
pub(crate) struct Bus<'a> {
  pub(crate) joypad: &'a mut Joypad,
  pub(crate) apu: &'a mut APU,
  pub(crate) timer: &'a mut Timer,
  pub(crate) serial: &'a mut Serial,
  pub(crate) cartridge: &'a mut Cartridge<'static>,
  pub(crate) mem: &'a mut Memory,
}

impl Bus<'_> {
  pub fn read(&self, address: u16) -> u8 {
    match address {
      // Cartridge ROM
      0x0000..=0x7FFF => self.cartridge.read_rom(address),

      // Cartridge RAM
      0xA000..=0xBFFF => self.cartridge.read_ram(address),

      // Joypad (P1)
      0xFF00 => self.joypad.read(address),

      // Serial link (SB/SC)
      0xFF01..=0xFF02 => self.serial.read(address),

      // Timer (DIV/TIMA/TMA/TAC)
      0xFF04..=0xFF07 => self.timer.read(address),

      // APU registers and wave RAM
      0xFF10..=0xFF3F => self.apu.read(address),

      // HDMA source/destination: write-only, read $FF.
      0xFF51..=0xFF54 => 0xFF,

      // HDMA length/mode/status: R/W; readback reports remaining length.
      // Unmapped on DMG (reads $FF).
      0xFF55 => {
        if self.mem.hdma_enabled() {
          self.mem.hdma_status()
        } else {
          0xFF
        }
      }

      // CGB PCM readback ($FF76/$FF77): the raw digital outputs of the
      // generation circuits, served by the APU. Read-only; unmapped ($FF)
      // on DMG.
      0xFF76 | 0xFF77 => {
        if self.mem.cgb() {
          self.apu.pcm(address)
        } else {
          0xFF
        }
      }

      // Plain memory (RAM, misc I/O incl. IF/LY/STAT, HRAM, IE)
      _ => self.mem.read(address),
    }
  }

  pub fn write(&mut self, address: u16, value: u8) {
    match address {
      // Cartridge ROM (mapper registers)
      0x0000..=0x7FFF => self.cartridge.write_rom(address, value),

      // Cartridge RAM
      0xA000..=0xBFFF => self.cartridge.write_ram(address, value),

      // Joypad (P1)
      0xFF00 => self.joypad.write(value, self.mem),

      // Serial link (SB/SC)
      0xFF01..=0xFF02 => self.serial.write(address, value, self.mem),

      // Timer (DIV/TIMA/TMA/TAC)
      0xFF04..=0xFF07 => self.timer.write(address, value),

      // APU registers and wave RAM
      0xFF10..=0xFF3F => self.apu.write(address, value),

      // OAM DMA ($FF46): 160-byte transfer into OAM.
      0xFF46 => self.oam_dma(value),

      // HDMA source/destination registers (write-only, CGB only).
      0xFF51..=0xFF54 if self.mem.hdma_enabled() => {
        self.mem.set_hdma_addr(address, value);
      }

      // HDMA length/mode/start (CGB only).
      0xFF55 if self.mem.hdma_enabled() => self.hdma_write(value),

      // PCM12/PCM34 ($FF76/$FF77): read-only, ignore writes.
      0xFF76 | 0xFF77 => {}

      // Plain memory
      _ => self.mem.write(address, value),
    }
  }

  /// OAM DMA transfer: copy 160 bytes from `page << 8` into OAM, reading
  /// the source through the bus so ROM, VRAM, WRAM, and HRAM all work as
  /// sources. The register is write-only; reads return $FF.
  ///
  /// Hardware blocks the CPU for 160 M-cycles and restricts access to
  /// HRAM mid-transfer; this model copies instantly (timing follow-up).
  /// A write mid-transfer restarts it, which the instant model satisfies
  /// trivially.
  fn oam_dma(&mut self, page: u8) {
    let base = u16::from(page) << 8;
    for i in 0..160u16 {
      let byte = self.read(base.wrapping_add(i));
      self.mem.set_oam(usize::from(i), byte);
    }
    self.mem.write(reg::OAM_DMA, 0xFF);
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
  fn hdma_write(&mut self, value: u8) {
    let hblank = value & 0x80 != 0;
    // Stop a running HBlank transfer by clearing bit 7 (Pan Docs).
    if self.mem.hdma_active() && !hblank {
      self.mem.terminate();
      return;
    }
    if hblank {
      let blocks = (value & 0x7F) + 1;
      self.mem.start_hblank(blocks);
      return;
    }
    // GDMA: synchronous full copy, CPU halted until complete. The source
    // is read through the bus so ROM/VRAM/WRAM/SRAM all work.
    let src = self.mem.hdma_src();
    let dst = self.mem.hdma_dst();
    let len = (u16::from(value & 0x7F) + 1).wrapping_mul(16);
    for j in 0..len {
      // Overflow past VRAM stops the transfer early (Pan Docs).
      if dst.wrapping_add(j) >= 0xA000 {
        break;
      }
      let byte = self.read(src.wrapping_add(j));
      self.mem.write(dst.wrapping_add(j), byte);
    }
    self.mem.finish_gdma();
  }
}
