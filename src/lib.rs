mod apu;
mod bus;
mod cartridge;
mod cpu;
pub mod instr;
mod joypad;
mod mem;
mod platform;
mod ppu;
mod serial;
mod timer;

use std::borrow::Cow;

use apu::APU;
use bus::Bus;
use cartridge::Cartridge;
pub use cartridge::{CartridgeError, FrozenClock, RealTimeClock};
use cpu::CPU;
use joypad::Joypad;
pub use joypad::Button;
use mem::Memory;
use ppu::PPU;
pub use ppu::Framebuffer;
use serial::Serial;
use timer::Timer;

pub struct Emulator {
  cpu: CPU,
  ppu: PPU,
  joypad: Joypad,
  apu: APU,
  timer: Timer,
  serial: Serial,
  cartridge: Cartridge<'static>,
  mem: Memory,
}

impl Emulator {
  /// Builds an emulator from a ROM image.
  ///
  /// # Panics
  ///
  /// Panics if the ROM header is invalid.
  pub fn new(rom: impl Into<Cow<'static, [u8]>>) -> Self {
    Self::try_new(rom).expect("failed to build cartridge")
  }

  /// Fallible constructor: validates the ROM header (mapper, sizes,
  /// checksum) instead of panicking. Hosts that must stay panic-free
  /// across FFI (e.g. wasm) use this.
  pub fn try_new(
    rom: impl Into<Cow<'static, [u8]>>,
  ) -> Result<Self, CartridgeError> {
    let cartridge = Cartridge::try_new(rom)?;
    Ok(Self {
      cpu: CPU::new(),
      ppu: PPU::new(),
      joypad: Joypad::new(),
      apu: APU::new(),
      timer: Timer::new(),
      serial: Serial::new(),
      cartridge,
      mem: Memory::new(),
    })
  }

  /// Install the wall clock driving MBC3's RTC (hosts with their own
  /// time source; a no-op for mappers without an RTC).
  pub fn set_clock(&mut self, clock: Box<dyn RealTimeClock>) {
    self.cartridge.set_clock(clock);
  }

  pub fn tick_cycles(&mut self, cycles_to_run: u64) -> u64 {
    let Self {
      cpu,
      ppu,
      joypad,
      apu,
      timer,
      serial,
      cartridge,
      mem,
    } = self;

    let mut cycles_advanced = 0;

    while cycles_advanced < cycles_to_run {
      // One instruction per iteration: the CPU reports how many cycles it
      // took, and each subsystem advances by that count in a single call.
      // The bus borrows end with the call, freeing the devices to tick.
      let cycles = cpu.tick(&mut Bus {
        joypad,
        apu,
        timer,
        serial,
        cartridge,
        mem,
      });

      apu.tick(cycles.into());
      timer.tick(cycles.into(), mem);
      ppu.tick(cycles.into(), mem);

      cycles_advanced += u64::from(cycles);
    }

    cycles_advanced
  }

  pub fn take_serial(&mut self) -> Vec<u8> {
    self.serial.take_output()
  }

  /// Drain mixed mono audio (44.1 kHz i16) accumulated since the last
  /// call. Frontends call this once per frame (~735 samples).
  pub fn take_audio(&mut self) -> Vec<i16> {
    self.apu.take_samples()
  }

  pub fn framebuffer(&self) -> &Framebuffer {
    self.ppu.framebuffer()
  }

  /// Host input: press or release a joypad button.
  pub fn set_button_pressed(&mut self, button: Button, pressed: bool) {
    self.joypad.set_pressed(button, pressed, &mut self.mem);
  }

  /// Host write to any address: routed through the bus so device
  /// side effects (mapper regs, APU, timer, joypad select) apply,
  /// exactly as for CPU writes.
  pub fn write(&mut self, address: u16, value: u8) {
    let Self {
      joypad,
      apu,
      timer,
      serial,
      cartridge,
      mem,
      ..
    } = self;
    Bus {
      joypad,
      apu,
      timer,
      serial,
      cartridge,
      mem,
    }
    .write(address, value);
  }

  /// Persist cartridge RAM to `path` when the game has a battery.
  /// No battery: no file is written; still returns Ok.
  pub fn save_battery(&self, path: &std::path::Path) -> std::io::Result<()> {
    if !self.cartridge.has_battery() {
      return Ok(());
    }
    std::fs::write(path, self.save_battery_bytes())
  }

  /// Restore cartridge RAM from `path` when the game has a battery.
  /// Missing file or no battery: no-op Ok.
  pub fn load_battery(&mut self, path: &std::path::Path) -> std::io::Result<()> {
    if !self.cartridge.has_battery() {
      return Ok(());
    }
    match std::fs::read(path) {
      Ok(data) => {
        self.load_battery_bytes(&data);
        Ok(())
      }
      Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
      Err(e) => Err(e),
    }
  }

  /// Cartridge RAM snapshot for hosts that persist it themselves
  /// (browser storage, save-state slots). Empty without a battery.
  /// Filesystem-free: the portable path wasm and tools use.
  pub fn save_battery_bytes(&self) -> Vec<u8> {
    if self.cartridge.has_battery() {
      self.cartridge.ram_bytes().to_vec()
    } else {
      Vec::new()
    }
  }

  /// Restore cartridge RAM from a snapshot. Short snapshots zero-pad
  /// the remainder; overlong ones truncate. No-op without a battery.
  pub fn load_battery_bytes(&mut self, data: &[u8]) {
    if self.cartridge.has_battery() {
      self.cartridge.load_ram(data);
    }
  }

  /// Rumble motor state (MBC5 rumble carts only). Frontends poll
  /// this per frame and drive host haptics.
  pub fn rumble(&self) -> bool {
    self.cartridge.rumble()
  }

  pub fn read(&mut self, address: u16) -> u8 {
    let Self {
      joypad,
      apu,
      timer,
      serial,
      cartridge,
      mem,
      ..
    } = self;
    Bus {
      joypad,
      apu,
      timer,
      serial,
      cartridge,
      mem,
    }
    .read(address)
  }
}
