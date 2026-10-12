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
    let mut checksum: u8 = 0;
    for &b in &rom[0x0134..=0x014C] {
      checksum = checksum.wrapping_sub(b).wrapping_sub(1);
    }
    rom[0x014D] = checksum;
    let static_rom: &'static [u8] = Box::leak(rom.into_boxed_slice());

    let mem = Box::leak(Box::new(Memory::new_in_mode(SystemMode::Cgb)));
    mem.write(0xC000, 0x10); // STOP
    mem.write(0xC001, 0x00); // its operand byte
    Bus::new(
      Box::leak(Box::new(Joypad::new())),
      Box::leak(Box::new(APU::new(SystemMode::Cgb))),
      Box::leak(Box::new(Timer::new())),
      Box::leak(Box::new(Serial::new())),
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
