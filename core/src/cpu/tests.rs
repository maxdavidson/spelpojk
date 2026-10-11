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

  #[test]
  fn stop_without_arm_leaves_speed_alone() {
    let mut bus = stopped_bus();
    cgb_cpu().tick(&mut bus);
    assert_eq!(bus.mem().speed(), Speed::Normal);
    assert_eq!(bus.mem().read(0xFF4D), 0x7E);
  }

  #[test]
  fn stop_clears_ime() {
    let mut bus = stopped_bus();
    let mut cpu = cgb_cpu();
    cpu.ime = true;
    cpu.tick(&mut bus);
    assert!(!cpu.ime);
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
mod flags {
  //! Flag-behavior test generated from `tools/opcodes.json`.
  //!
  //! For every one of the 512 opcodes we execute the instruction against a
  //! fixed CPU state and assert that each flag matches the spec from the JSON:
  //! a flag marked `0`/`1` must be cleared/set, a flag marked `-` must be
  //! unchanged, and a computed (data-dependent) flag is not asserted. The
  //! initial F is derived from the spec so that any deviation is detectable:
  //! a flag that must end up 1 (unchanged or set) and one that must end up 0
  //! (cleared) both start at 1, so a spurious clear or a failed clear is caught.

  use super::*;
  use crate::apu::APU;
  use crate::bus::Bus;
  use crate::cartridge::Cartridge;
  use crate::joypad::Joypad;
  use crate::memory::Memory;
  use crate::serial::Serial;
  use crate::timer::Timer;

  include!("../opcode_flags_table.rs");

  // Flag slot encodings (2 bits each), matching the table header.
  const UNCHANGED: u8 = 0;
  const SET: u8 = 1;
  const CLEARED: u8 = 2;
  const COMPUTED: u8 = 3;

  fn slot(spec: u8, i: u32) -> u8 {
    (spec >> (i * 2)) & 3
  }

  /// A minimal valid 64 KiB ROM (Mapper None) so we can build a real
  /// Cartridge. Only the header fields the loader validates are set.
  /// (64 KiB is the smallest size with a valid ROM-size code: 0x01.)
  fn test_cartridge() -> Cartridge<'static> {
    let mut rom = vec![0u8; 64 * 1024];
    rom[0x0147] = 0x00; // cartridge type: Mapper None
    rom[0x0148] = 0x01; // ROM size: 2 banks (64 KiB)
    rom[0x0149] = 0x00; // RAM size: none
    let mut checksum: u8 = 0;
    for &b in &rom[0x0134..=0x014C] {
      checksum = checksum.wrapping_sub(b).wrapping_sub(1);
    }
    rom[0x014D] = checksum;
    let static_rom: &'static [u8] = Box::leak(rom.into_boxed_slice());
    Cartridge::try_new(static_rom).expect("valid test ROM")
  }

  /// Initial F derived from the spec so every deviation is detectable.
  fn initial_flags(spec: u8) -> Flags {
    let mut f = Flags::empty();
    for (i, flag) in [
      (0u32, Flags::Z),
      (1, Flags::N),
      (2, Flags::H),
      (3, Flags::C),
    ] {
      // Start at 1 when the flag must end up 1 (unchanged) or must be cleared
      // (so a failed clear is visible); start at 0 when it must be set or is
      // computed (arbitrary, since it is not asserted).
      f.set(flag, matches!(slot(spec, i), UNCHANGED | CLEARED));
    }
    f
  }

  #[test]
  fn flags_match_opcode_reference() {
    let mut cartridge = test_cartridge();
    let mut apu = APU::new(SystemMode::Dmg);
    let mut timer = Timer::new();
    let mut serial = Serial::new();
    let mut joypad = Joypad::new();
    let mut mem = Memory::new();
    let mut bus = Bus::new(
      &mut joypad,
      &mut apu,
      &mut timer,
      &mut serial,
      &mut cartridge,
      &mut mem,
    );

    for &(op, sub, o1, o2, spec) in FLAG_TABLE {
      let initial = initial_flags(spec);

      // A fresh CPU with a fixed, distinctive register state.
      let mut cpu = CPU::new_in_mode(SystemMode::Dmg);
      cpu.a = 0x13;
      cpu.b = 0x24;
      cpu.c = 0x35;
      cpu.d = 0x46;
      cpu.e = 0x57;
      cpu.h = 0xC1; // HL = 0xC100 (WRAM)
      cpu.l = 0x00;
      cpu.sp = 0xC200;
      cpu.pc = 0xC000; // execute from WRAM so we can write the opcode bytes
      cpu.f = initial;

      // Lay down the instruction and the memory it touches.
      let bytes = if op == 0xCB {
        [0xCB, sub, o2]
      } else {
        [op, o1, o2]
      };
      for (i, b) in bytes.iter().enumerate() {
        let i = u16::try_from(i).expect("test writes fit in WRAM");
        bus.write(0xC000 + i, *b);
      }
      bus.write(0xC100, 0x5A); // (HL)
      bus.write(0xC200, 0x34); // stack lo (RET pops 0x1234)
      bus.write(0xC201, 0x12); // stack hi

      cpu.tick(&mut bus);

      // Check each flag against the spec.
      let checks = [
        (Flags::Z, "Z"),
        (Flags::N, "N"),
        (Flags::H, "H"),
        (Flags::C, "C"),
      ];
      for (i, (flag, name)) in checks.iter().enumerate() {
        let i = u32::try_from(i).expect("flag index fits");
        let s = slot(spec, i);
        let is_set = cpu.f.contains(*flag);
        match s {
          UNCHANGED => assert_eq!(
            is_set,
            initial.contains(*flag),
            "op={op:#04x} sub={sub:#04x}: flag {name} should be unchanged"
          ),
          SET => assert!(
            is_set,
            "op={op:#04x} sub={sub:#04x}: flag {name} should be set"
          ),
          CLEARED => assert!(
            !is_set,
            "op={op:#04x} sub={sub:#04x}: flag {name} should be cleared"
          ),
          COMPUTED => {} // data-dependent; not asserted
          _ => unreachable!(),
        }
      }
    }
  }
}
