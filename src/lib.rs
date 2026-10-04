mod apu;
mod cartridge;
mod cpu;
mod mmu;
mod platform;
mod ppu;
mod timers;

use apu::APU;
use cpu::CPU;
use mmu::MMU;
use ppu::PPU;
use timers::Timers;

pub struct Emulator {
  cpu: CPU,
  apu: APU,
  mmu: MMU,
  ppu: PPU,
  timers: Timers,
  total_cycles: u64,
}

struct ApuContext<'a> {
  mmu: &'a mut MMU,
}

struct PpuContext<'a> {
  mmu: &'a mut MMU,
}

struct TimersContext<'a> {
  mmu: &'a mut MMU,
}

struct CpuContext<'a> {
  mmu: &'a mut MMU,
  ppu: &'a PPU,
}

impl Emulator {
  pub fn tick_cycles(&mut self, cycles_to_run: u64) -> u64 {
    let Self {
      cpu,
      mmu,
      ppu,
      apu,
      timers,
      total_cycles,
    } = self;

    let mut cycles_advanced = 0;

    while cycles_advanced < cycles_to_run {
      let cycles = cpu.tick(CpuContext { mmu, ppu });

      for _ in 0..=cycles {
        timers.tick(TimersContext { mmu });
        ppu.tick(PpuContext { mmu });
        apu.tick(ApuContext { mmu });
        // joypad.tick(JoypadContext { mmu });
        // dma.tick(DmaContext { mmu });
      }

      cycles_advanced += u64::from(cycles);
    }

    *total_cycles += cycles_advanced;

    cycles_advanced
  }
}
