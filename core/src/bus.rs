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
//! 0xFEA0-0xFEFF: Not usable ($00 on DMG, $FF while OAM is locked)
//! 0xFF00-0xFF7F: I/O Registers (128 bytes)
//! 0xFF80-0xFFFE: HRAM (High RAM, 127 bytes)
//! 0xFFFF: IE Register (Interrupt Enable)
use crate::apu::APU;
use crate::cartridge::Cartridge;
use crate::interrupts::Interrupts;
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

/// Every device behind the bus: the machine, less the CPU and the PPU, which
/// the scheduler borrows alongside them.
pub(crate) struct Devices {
  pub(crate) joypad: Joypad,
  pub(crate) apu: APU,
  pub(crate) timer: Timer,
  pub(crate) serial: Serial,
  pub(crate) cartridge: Cartridge,
  pub(crate) mem: Memory,
}

impl Devices {
  /// The bus over these devices.
  pub(crate) fn bus(&mut self) -> Bus<'_> {
    Bus {
      dev: self,
      #[cfg(test)]
      log: None,
      #[cfg(test)]
      m_cycle: Cell::new(0),
    }
  }
}

/// The address map over the [`Devices`], threaded through CPU execution.
/// Borrowed for each phase; never stored.
pub(crate) struct Bus<'a> {
  dev: &'a mut Devices,
  /// Every access through the bus, when a test has asked for them.
  #[cfg(test)]
  log: Option<&'a RefCell<Vec<Access>>>,
  /// M-cycle that the next access belongs to (see `set_m_cycle`).
  #[cfg(test)]
  m_cycle: Cell<u32>,
}

#[cfg(test)]
impl<'a> Bus<'a> {
  /// Record every access through the bus into `log`, so a test can check
  /// which bytes a CPU step touches, and in what order.
  pub(crate) fn logging(mut self, log: &'a RefCell<Vec<Access>>) -> Self {
    self.log = Some(log);
    self
  }
}

impl Bus<'_> {
  /// The APU behind the bus, for unit tests that drive it directly.
  #[cfg(test)]
  pub(crate) fn apu(&mut self) -> &mut APU {
    &mut self.dev.apu
  }

  /// Memory behind the bus, for unit tests that poke it directly.
  #[cfg(test)]
  pub(crate) fn mem(&mut self) -> &mut Memory {
    &mut self.dev.mem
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
    self.dev.mem.interrupt_enable() & self.dev.mem.interrupt_flags() & 0x1F != 0
  }

  /// IE and IF, read without a bus access (the micro-op executor's samples).
  pub(crate) fn ie_untraced(&self) -> u8 {
    self.dev.mem.interrupt_enable()
  }

  pub(crate) fn if_untraced(&self) -> u8 {
    self.dev.mem.interrupt_flags()
  }

  /// Dispatch clears the IF bit of the interrupt it serves.
  pub(crate) fn acknowledge_interrupt(&mut self, bits: u8) {
    self.dev.mem.acknowledge_interrupt(bits);
  }

  /// Whether a held button exits STOP at once (see `Joypad::exits_stop`).
  pub(crate) fn joypad_exits_stop(&self) -> bool {
    self.dev.joypad.exits_stop()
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
  /// Returns whether the speed changed.
  pub(crate) fn perform_speed_switch(&mut self) -> bool {
    let before = self.dev.mem.speed();
    self.dev.mem.perform_speed_switch() != before
  }

  /// DIV reset, applied at STOP (see `Timer::reset_div`).
  pub(crate) fn reset_div(&mut self) {
    self.dev.timer.reset_div();
  }

  pub fn read(&self, address: u16) -> u8 {
    let address = self.dma_wram_address(address, false);
    let value = self
      .dma_conflict(address, false)
      .unwrap_or_else(|| self.read_device(address));
    #[cfg(test)]
    self.record(false, address, value);
    value
  }

  /// The OAM bug's read-with-increment case (see `Memory::oam_bug_read_idu`).
  pub(crate) fn oam_bug_idu(&mut self) {
    self.dev.mem.oam_bug_read_idu();
  }

  /// The OAM bug for one CPU access (see `Memory::oam_bug_access`).
  pub(crate) fn oam_bug(&mut self, write: bool) {
    self.dev.mem.oam_bug_access(write);
  }

  /// The bus map with no CPU access locks: what a host or debugger reads.
  pub(crate) fn read_unlocked(&self, address: u16) -> u8 {
    self.read_device(address)
  }

  fn read_device(&self, address: u16) -> u8 {
    match address {
      // Cartridge ROM
      0x0000..=0x7FFF => self.dev.cartridge.read_rom(address),

      // Cartridge RAM
      0xA000..=0xBFFF => self.dev.cartridge.read_ram(address),

      // VRAM, WRAM and its echo
      0x8000..=0x9FFF | 0xC000..=0xFDFF => self.dev.mem.read_ram(address),

      // Joypad (P1)
      0xFF00 => self.dev.joypad.read(address),

      // Serial link (SB/SC)
      0xFF01..=0xFF02 => self.dev.serial.read(address),

      // Timer (DIV/TIMA/TMA/TAC)
      0xFF04..=0xFF07 => self.dev.timer.read(address),

      // APU registers and wave RAM
      0xFF10..=0xFF3F => self.dev.apu.read(address),

      // HDMA source/destination: write-only, read $FF.
      0xFF51..=0xFF54 => 0xFF,

      // HDMA length/mode/status: R/W; readback reports remaining length.
      // Unmapped on DMG (reads $FF).
      0xFF55 => {
        if self.dev.mem.hdma_enabled() {
          self.dev.mem.hdma_status()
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
        if self.dev.mem.cgb() {
          self.dev.apu.pcm(address)
        } else {
          0xFF
        }
      }

      // Plain memory (RAM, misc I/O incl. IF/LY/STAT, HRAM, IE)
      _ => self.dev.mem.read_dyn(address),
    }
  }

  pub fn write(&mut self, address: u16, value: u8) {
    #[cfg(test)]
    self.record(true, address, value);
    let address = self.dma_wram_address(address, true);
    if self.write_dropped(address) {
      // A write on the bus the DMA reads from puts its value on that bus,
      // and the DMA copies it instead (Gambatte oamdma busypush). Not on
      // CGB's WRAM bus.
      if self.dev.mem.oam_dma_reading().is_some()
        && !(0xFE00..=0xFFFF).contains(&address)
        && self.ppu_lock(address, true).is_none()
        && self.same_bus_as_dma(address)
        && !(self.dev.mem.cgb() && (0xC000..=0xFDFF).contains(&address))
      {
        self.dev.mem.set_oam_dma_bus(value);
      }
      return;
    }
    match address {
      // Cartridge ROM (mapper registers)
      0x0000..=0x7FFF => self.dev.cartridge.write_rom(address, value),

      // Cartridge RAM
      0xA000..=0xBFFF => self.dev.cartridge.write_ram(address, value),

      // Joypad (P1)
      0xFF00 => self.dev.joypad.write(value, &mut self.dev.mem),

      // Serial link (SB/SC)
      0xFF01..=0xFF02 => {
        self.dev.serial.write(address, value, &mut self.dev.mem)
      }

      // Timer (DIV/TIMA/TMA/TAC)
      0xFF04..=0xFF07 => self.dev.timer.write(address, value),

      // APU registers and wave RAM
      0xFF10..=0xFF3F => self.dev.apu.write(address, value),

      // LCDC: turning the LCD on can raise the LY=LYC interrupt at once.
      0xFF40 => self.lcdc_write(value),

      // DMG palettes: the LCD sees old OR new for a dot first (SameBoy
      // `GB_CONFLICT_PALETTE_DMG`).
      0xFF47..=0xFF49 if !self.dev.mem.cgb() => {
        let old = self.dev.mem.read(address);
        self.dev.mem.set_palette_glitch(address, old | value);
        self.dev.mem.write(address, value);
      }

      // STAT: bits 2-0 are read-only. On DMG the write first sets every
      // interrupt source for a moment (see `PPU::tick`).
      0xFF41 => {
        let old = self.dev.mem.read(reg::STAT);
        self.dev.mem.write(reg::STAT, (value & 0x78) | (old & 0x07));
        if !self.dev.mem.cgb() {
          self.dev.mem.set_stat_write_glitch();
        }
      }

      // OAM DMA ($FF46): 160-byte transfer into OAM.
      0xFF46 => self.oam_dma(value),

      // HDMA source/destination registers (write-only, CGB only).
      0xFF51..=0xFF54 if self.dev.mem.hdma_enabled() => {
        self.dev.mem.set_hdma_addr(address, value);
      }

      // HDMA length/mode/start (CGB only).
      0xFF55 if self.dev.mem.hdma_enabled() => self.hdma_write(value),

      // PCM12/PCM34 ($FF76/$FF77): read-only, ignore writes.
      0xFF76 | 0xFF77 => {}

      // Plain memory
      _ => self.dev.mem.write_dyn(address, value),
    }
  }

  /// LCDC ($FF40). Turning the LCD on restarts the LY=LYC comparison with
  /// LY=0 within the write, earlier than the PPU's own STAT edges, so a
  /// rising LY=LYC interrupt is requested here, in time for dispatch before
  /// the next instruction (Mooneye stat_lyc_onoff). The PPU then sees the
  /// line already high. The flag kept from LCD off decides whether it rises.
  fn lcdc_write(&mut self, value: u8) {
    let was_on = self.dev.mem.read(reg::LCDC) & 0x80 != 0;
    self.dev.mem.write(reg::LCDC, value);
    if !was_on && value & 0x80 != 0 {
      let stat = self.dev.mem.read(reg::STAT);
      let rises = stat & 0x40 != 0 && stat & 0x04 == 0;
      if rises && self.dev.mem.read(reg::LYC) == 0 {
        self.dev.mem.request_interrupt(Interrupts::STAT);
      }
    }
  }

  /// OAM DMA ($FF46): starts a 160-M-cycle transfer. Its bytes are copied
  /// one per M-cycle by `oam_dma_tick`, which the engine calls as M-cycles
  /// complete. A write restarts the transfer. Reads of $FF46 return the last
  /// value written (Mooneye acceptance/oam_dma/reg_read).
  fn oam_dma(&mut self, page: u8) {
    self.dev.mem.start_oam_dma(page);
    self.dev.mem.write(reg::OAM_DMA, page);
  }

  /// Run the devices through one M-cycle the CPU just spent. Returns the
  /// master-clock T-cycles it spanned. Double speed halves the master clocks
  /// an M-cycle spans; the timer and serial run on the CPU clock, which is
  /// what `cpu_scaled` gives. The APU's frame sequencer follows DIV, so it
  /// takes the counter once the timer has run the M-cycle. OAM DMA moves one
  /// byte per M-cycle.
  #[inline(never)]
  pub(crate) fn tick_devices(&mut self, ppu: &mut crate::ppu::PPU) -> u32 {
    let speed = self.dev.mem.speed();
    let t = crate::time::MCycles(1).as_t(speed);
    // Serial sees the counter as it was before this M-cycle's timer ticks.
    let counter = self.dev.timer.counter();
    self.dev.timer.tick(t.cpu_scaled(speed), &mut self.dev.mem);
    self
      .dev
      .apu
      .tick(t, div_apu_bit(self.dev.timer.counter(), speed));
    self
      .dev
      .serial
      .tick(t.cpu_scaled(speed), counter, &mut self.dev.mem);
    ppu.tick(t, &mut self.dev.mem);
    self.oam_dma_tick();
    t.0
  }

  /// Copy the next byte of a running OAM DMA transfer. Its source is read
  /// with `read_device`, which the transfer's own bus lockout does not apply to.
  #[inline]
  pub(crate) fn oam_dma_tick(&mut self) {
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
  fn dma_conflict(&self, address: u16, write: bool) -> Option<u8> {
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

  /// The PPU's access locks: OAM reads give $FF in modes 2 and 3, and VRAM
  /// reads give $FF in mode 3 (Pan Docs "VRAM" and "OAM"). Writes are dropped
  /// the same way (see `write_dropped`), over their own dots.
  fn ppu_lock(&self, address: u16, write: bool) -> Option<u8> {
    let locks = self.dev.mem.ppu_locks();
    let (oam_locked, vram_locked) = if write {
      (locks.oam_write, locks.vram_write)
    } else {
      (locks.oam_read, locks.vram_read)
    };
    let oam = (0xFE00..=0xFEFF).contains(&address) && oam_locked;
    let vram = (0x8000..=0x9FFF).contains(&address) && vram_locked;
    (oam || vram).then_some(0xFF)
  }

  /// Whether `address` is on the bus the OAM DMA reads from: video RAM, or
  /// the cartridge with WRAM. On CGB WRAM has a bus of its own.
  fn same_bus_as_dma(&self, address: u16) -> bool {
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
  fn dma_wram_address(&self, address: u16, write: bool) -> u16 {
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

  /// Whether a CPU write is dropped during an OAM DMA. The same rule as reads,
  /// except that $FF46 stays writable so a write can restart the transfer.
  fn write_dropped(&self, address: u16) -> bool {
    address != reg::OAM_DMA && self.dma_conflict(address, true).is_some()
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
}

/// The DIV-APU input for a timer counter, whose high byte is DIV: bit 4 of DIV
/// (counter bit 12) at normal speed, bit 5 (counter bit 13) at double speed,
/// since the counter runs at the CPU clock (Pan Docs "Audio Details",
/// "DIV-APU").
fn div_apu_bit(counter: u16, speed: crate::time::Speed) -> bool {
  let bit = match speed {
    crate::time::Speed::Normal => 12,
    crate::time::Speed::Double => 13,
  };
  counter & (1 << bit) != 0
}
