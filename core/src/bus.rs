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
use crate::memory::{Memory, reg};
use crate::serial::Serial;
use crate::timer::Timer;
#[cfg(test)]
use std::cell::{Cell, RefCell};

/// One access the CPU made through the bus, for the micro-op oracle tests.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Access {
  /// M-cycle the access belongs to, as the executor reports it. The legacy
  /// path reports 0, because it has no M-cycle positions.
  pub(crate) m: u32,
  pub(crate) write: bool,
  pub(crate) addr: u16,
  pub(crate) value: u8,
}

/// Borrowed view of every addressable device, threaded through CPU
/// execution. Built fresh for each phase from the engine's owned
/// devices; never stored.
pub(crate) struct Bus<'a> {
  joypad: &'a mut Joypad,
  apu: &'a mut APU,
  timer: &'a mut Timer,
  serial: &'a mut Serial,
  cartridge: &'a mut Cartridge,
  mem: &'a mut Memory,
  /// Every access through the bus, when a test has asked for them.
  #[cfg(test)]
  log: Option<&'a RefCell<Vec<Access>>>,
  /// M-cycle that the next access belongs to (see `set_m_cycle`).
  #[cfg(test)]
  m_cycle: Cell<u32>,
}

impl<'a> Bus<'a> {
  /// The bus over the devices a CPU step touches.
  pub(crate) fn new(
    joypad: &'a mut Joypad,
    apu: &'a mut APU,
    timer: &'a mut Timer,
    serial: &'a mut Serial,
    cartridge: &'a mut Cartridge,
    mem: &'a mut Memory,
  ) -> Self {
    Self {
      joypad,
      apu,
      timer,
      serial,
      cartridge,
      mem,
      #[cfg(test)]
      log: None,
      #[cfg(test)]
      m_cycle: Cell::new(0),
    }
  }

  /// Record every access through the bus into `log`, so a test can check
  /// which bytes a CPU step touches, and in what order.
  #[cfg(test)]
  pub(crate) fn logging(mut self, log: &'a RefCell<Vec<Access>>) -> Self {
    self.log = Some(log);
    self
  }
}

impl Bus<'_> {
  /// The APU behind the bus, for unit tests that drive it directly.
  #[cfg(test)]
  pub(crate) fn apu(&mut self) -> &mut APU {
    self.apu
  }

  /// Memory behind the bus, for unit tests that poke it directly.
  #[cfg(test)]
  pub(crate) fn mem(&mut self) -> &mut Memory {
    self.mem
  }

  /// Name the M-cycle the next access belongs to. Only the tests record it.
  #[cfg(test)]
  pub(crate) fn set_m_cycle(&self, m: u32) {
    self.m_cycle.set(m);
  }

  /// Release builds keep no M-cycle record, so this does nothing there.
  #[cfg(not(test))]
  pub(crate) fn set_m_cycle(&self, _m: u32) {}

  /// Whether IE & IF has a bit set, read without a bus access. The micro-op
  /// executor uses it for the STOP and HALT checks; the legacy path reads the
  /// same two registers through the bus.
  pub(crate) fn irq_pending_untraced(&self) -> bool {
    self.mem.interrupt_enable() & self.mem.interrupt_flags() & 0x1F != 0
  }

  /// IE and IF, read without a bus access (the micro-op executor's samples).
  pub(crate) fn ie_untraced(&self) -> u8 {
    self.mem.interrupt_enable()
  }

  pub(crate) fn if_untraced(&self) -> u8 {
    self.mem.interrupt_flags()
  }

  /// Dispatch clears the IF bit of the interrupt it serves.
  pub(crate) fn acknowledge_interrupt(&mut self, bits: u8) {
    self.mem.acknowledge_interrupt(bits);
  }

  /// Whether a held button exits STOP at once (see `Joypad::exits_stop`).
  pub(crate) fn joypad_exits_stop(&self) -> bool {
    self.joypad.exits_stop()
  }

  /// Append to the access log, if a test asked for one.
  #[cfg(test)]
  fn record(&self, write: bool, addr: u16, value: u8) {
    if let Some(log) = self.log {
      log.borrow_mut().push(Access {
        m: self.m_cycle.get(),
        write,
        addr,
        value,
      });
    }
  }

  /// KEY1 speed switch, applied at STOP (see `Memory::perform_speed_switch`).
  pub(crate) fn perform_speed_switch(&mut self) {
    self.mem.perform_speed_switch();
  }

  /// DIV reset, applied at STOP (see `Timer::reset_div`).
  pub(crate) fn reset_div(&mut self) {
    self.timer.reset_div();
  }

  pub fn read(&self, address: u16) -> u8 {
    let value = self.read_device(address);
    #[cfg(test)]
    self.record(false, address, value);
    value
  }

  fn read_device(&self, address: u16) -> u8 {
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
      // on DMG. Pan Docs "Hardware Registers" lists PCM12/PCM34 as
      // CGB-only, so $FF here is DMG's own behaviour — NOT an unused
      // register defaulting to zero. The CGB exposes 4-bit raw DAC
      // values there (PCM12 packs CH1 low-nibble / CH2 high-nibble,
      // PCM34 packs CH3 / CH4).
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
    #[cfg(test)]
    self.record(true, address, value);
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
  /// sources. Reads return the last value written.
  ///
  /// Pan Docs "OAM DMA Transfer": the transfer takes 160 M-cycles
  /// (640 dots at normal speed), the source is $XX00-$XX9F with
  /// XX = $00 to $DF, and the destination is $FE00-$FE9F. This model
  /// copies instantly (timing follow-up). The instant copy hides all
  /// of the following, none of which are modelled:
  ///
  /// - the 160 M-cycles of blocked CPU time;
  /// - the CPU being restricted to HRAM throughout (Pan Docs "OAM DMA
  ///   bus conflicts": "during OAM DMA, the CPU can access only HRAM");
  /// - the PPU reading corrupted objects — off-screen in mode 2, and a
  ///   wrong tile/attributes in mode 3;
  /// - DMG's source-page behaviour for a page in $E000-$FFFF, which is
  ///   past the documented $00-$DF source range and which this model
  ///   reads through the ordinary bus like any other page.
  ///
  /// A write mid-transfer restarts it, which the instant model satisfies
  /// trivially.
  fn oam_dma(&mut self, page: u8) {
    let base = u16::from(page) << 8;
    for i in 0..160u16 {
      let byte = self.read(base.wrapping_add(i));
      self.mem.set_oam(usize::from(i), byte);
    }
    // $FF46 reads back the last value written (Mooneye
    // acceptance/oam_dma/reg_read). The transfer does not keep the value,
    // so it is stored in the I/O array, which is what a read of $FF46 returns.
    self.mem.write(reg::OAM_DMA, page);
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
