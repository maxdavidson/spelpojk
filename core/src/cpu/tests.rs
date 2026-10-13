use crate::test_support::fix_header_checksum;
use super::*;

#[cfg(test)]
mod stop_speed {
  use super::*;
  use crate::apu::APU;
  use crate::cartridge::Cartridge;
  use crate::joypad::Joypad;
  use crate::memory::Memory;
  use crate::serial::Serial;
  use crate::time::Speed;
  use crate::timer::Timer;

  /// A bus over CGB memory with STOP laid down at $C000, where
  /// [`cgb_cpu`] starts. Leaked so the borrows can outlive the call.
  fn stopped_bus() -> Bus<'static> {
    let mut rom = vec![0u8; 32 * 1024];
    rom[0x0143] = 0xC0; // CGB required
    rom[0x0148] = 0x00; // 32 KiB
        fix_header_checksum(&mut rom);
    let static_rom: &'static [u8] = Box::leak(rom.into_boxed_slice());

    let mem = Box::leak(Box::new(Memory::new_in_mode(SystemMode::Cgb)));
    mem.write(0xC000, 0x10); // STOP
    mem.write(0xC001, 0x00); // its operand byte
    Bus::new(
      Box::leak(Box::new(Joypad::new())),
      Box::leak(Box::new(APU::new(SystemMode::Cgb))),
      Box::leak(Box::new(Timer::new_in_mode(SystemMode::Cgb))),
      Box::leak(Box::new(Serial::new_in_mode(crate::SystemMode::Dmg))),
      Box::leak(Box::new(
        Cartridge::try_new(static_rom).expect("valid test ROM"),
      )),
      mem,
    )
  }

  fn cgb_cpu() -> CPU {
    let mut cpu = CPU::new_in_mode(SystemMode::Cgb);
    cpu.pc = 0xC000;
    cpu
  }

  #[test]
  fn stop_switches_speed_when_armed() {
    let mut bus = stopped_bus();
    bus.mem().write(0xFF4D, 0x01); // arm
    cgb_cpu().tick(&mut bus);
    assert_eq!(bus.mem().speed(), Speed::Double);
    // The handshake cleared the arm; bit 7 now reports double speed.
    assert_eq!(bus.mem().read(0xFF4D), 0xFE);
  }

  /// STOP does not change IME, whether it was set or clear.
  #[test]
  fn stop_leaves_ime_alone() {
    for ime in [false, true] {
      let mut bus = stopped_bus();
      let mut cpu = cgb_cpu();
      cpu.ime = ime;
      cpu.tick(&mut bus);
      assert_eq!(cpu.ime, ime, "STOP with IME={ime}");
    }
  }

  #[test]
  fn stop_without_arm_leaves_speed_alone() {
    let mut bus = stopped_bus();
    cgb_cpu().tick(&mut bus);
    assert_eq!(bus.mem().speed(), Speed::Normal);
    assert_eq!(bus.mem().read(0xFF4D), 0x7E);
  }

  #[test]
  fn repeated_armed_stops_toggle_back() {
    let mut bus = stopped_bus();
    for _ in 0..2 {
      bus.mem().write(0xFF4D, 0x01);
      cgb_cpu().tick(&mut bus);
    }
    assert_eq!(bus.mem().speed(), Speed::Normal);
  }
}

#[cfg(test)]
mod post_boot {
  use super::*;

  #[test]
  fn dmg_registers() {
    let cpu = CPU::new_in_mode(SystemMode::Dmg);
    assert_eq!(
      (
        cpu.a,
        cpu.f.bits(),
        cpu.b,
        cpu.c,
        cpu.d,
        cpu.e,
        cpu.h,
        cpu.l
      ),
      (0x01, 0xB0, 0x00, 0x13, 0x00, 0xD8, 0x01, 0x4D)
    );
    assert_eq!((cpu.sp, cpu.pc), (0xFFFE, 0x0100));
  }

  #[test]
  fn cgb_registers() {
    let cpu = CPU::new_in_mode(SystemMode::Cgb);
    assert_eq!(
      (
        cpu.a,
        cpu.f.bits(),
        cpu.b,
        cpu.c,
        cpu.d,
        cpu.e,
        cpu.h,
        cpu.l
      ),
      (0x11, 0x80, 0x00, 0x00, 0xFF, 0x56, 0x00, 0x0D)
    );
    assert_eq!((cpu.sp, cpu.pc), (0xFFFE, 0x0100));
  }
}

#[cfg(test)]
mod halt_bug {
  use super::*;
  use crate::apu::APU;
  use crate::cartridge::Cartridge;
  use crate::joypad::Joypad;
  use crate::memory::Memory;
  use crate::serial::Serial;
  use crate::timer::Timer;
  use std::cell::RefCell;

  /// One CPU step with `code` at $C000 and the halt bug armed. Returns the
  /// CPU afterwards and every address read through the bus, in order.
  fn step_bugged(code: &[u8]) -> (CPU, Vec<u16>) {
    run_step(code, true)
  }

  fn run_step(code: &[u8], bugged: bool) -> (CPU, Vec<u16>) {
    let mut rom = vec![0u8; 32 * 1024];
    fix_header_checksum(&mut rom);
    let mut cartridge = Cartridge::try_new(rom).expect("valid test ROM");
    let mut joypad = Joypad::new();
    let mut apu = APU::new(SystemMode::Dmg);
    let mut timer = Timer::new_in_mode(SystemMode::Dmg);
    let mut serial = Serial::new_in_mode(crate::SystemMode::Dmg);
    let mut mem = Memory::new_in_mode(SystemMode::Dmg);
    for (i, byte) in code.iter().enumerate() {
      mem.write(0xC000 + i as u16, *byte);
    }

    let mut cpu = CPU::new_in_mode(SystemMode::Dmg);
    cpu.pc = 0xC000;
    cpu.ime = false;
    cpu.halt_bug = bugged;

    let log = RefCell::new(Vec::new());
    let mut bus = Bus::new(
      &mut joypad,
      &mut apu,
      &mut timer,
      &mut serial,
      &mut cartridge,
      &mut mem,
    )
    .logging(&log);
    cpu.tick(&mut bus);
    drop(bus);
    (cpu, log.into_inner().into_iter().map(|a| a.addr).collect())
  }

  /// The bugged fetch reads the opcode once and then nothing else for a
  /// one-byte instruction: NOP is re-run from the same address.
  #[test]
  fn one_byte_instruction_reads_only_its_opcode() {
    let (cpu, reads) = step_bugged(&[0x00]);
    assert_eq!(reads, [0xC000]);
    assert_eq!(cpu.pc, 0xC000);
  }

  /// `LD B,n` under the bug: the operand is the opcode byte itself, read
  /// from PC, so B takes $06 and the next fetch is at $C001. Only the two
  /// bytes the instruction uses are read.
  #[test]
  fn two_byte_instruction_reads_only_the_bytes_it_uses() {
    let (cpu, reads) = step_bugged(&[0x06, 0x42]);
    assert_eq!(reads, [0xC000, 0xC000]);
    assert_eq!(cpu.b, 0x06);
    assert_eq!(cpu.pc, 0xC001);
  }

  /// `LD BC,nn` under the bug: operands come from $C000 and $C001.
  #[test]
  fn three_byte_instruction_reads_its_operands_from_pc() {
    let (cpu, reads) = step_bugged(&[0x01, 0x34, 0x12]);
    assert_eq!(reads, [0xC000, 0xC000, 0xC001]);
    // Low operand is the opcode byte ($01), high operand is $34.
    assert_eq!((cpu.b, cpu.c), (0x34, 0x01));
    assert_eq!(cpu.pc, 0xC002);
  }

  /// Without the bug, the same `LD B,n` reads its opcode and its one
  /// operand, and nothing more.
  #[test]
  fn unbugged_two_byte_instruction_reads_opcode_and_operand() {
    let (cpu, reads) = run_step(&[0x06, 0x42], false);
    assert_eq!(reads, [0xC000, 0xC001]);
    assert_eq!(cpu.b, 0x42);
    assert_eq!(cpu.pc, 0xC002);
  }
}
