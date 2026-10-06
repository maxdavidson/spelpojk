mod apu;
mod bus;
mod cartridge;
mod cpu;
pub mod instr;
mod mem;
mod platform;
mod ppu;
mod serial;
mod timer;

use std::borrow::Cow;

use apu::APU;
use bus::Bus;
use cartridge::Cartridge;
use cpu::CPU;
use mem::Memory;
use ppu::PPU;
use serial::Serial;
use timer::Timer;

pub struct Emulator {
  cpu: CPU,
  ppu: PPU,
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
    let cartridge = Cartridge::try_new(rom).expect("failed to build cartridge");
    Self {
      cpu: CPU::new(),
      ppu: PPU::new(),
      apu: APU::new(),
      timer: Timer::new(),
      serial: Serial::new(),
      cartridge,
      mem: Memory::new(),
    }
  }

  pub fn tick_cycles(&mut self, cycles_to_run: u64) -> u64 {
    let Self {
      cpu,
      ppu,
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

  pub fn read(&mut self, address: u16) -> u8 {
    let Self {
      apu,
      timer,
      serial,
      cartridge,
      mem,
      ..
    } = self;
    Bus {
      apu,
      timer,
      serial,
      cartridge,
      mem,
    }
    .read(address)
  }
}
