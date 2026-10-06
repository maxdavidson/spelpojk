//! Joypad integration tests: the $FF00 matrix through the bus, and an
//! end-to-end button-press interrupt.
//!
//! Programs are assembled from `Instruction` values (see `instr.rs`);
//! results are observed in WRAM through `Emulator::read`.

use spelpojk::Emulator;
use spelpojk::instr::{Alu, Cond, Instruction as I, Reg16, Reg8};
use spelpojk::{Button, instr};

/// Assemble a program into bytes.
fn asm(program: &[I]) -> Vec<u8> {
  program.iter().flat_map(I::encoding).collect()
}

/// 32 KiB zeroed ROM with a valid header (mapper None, matching size,
/// valid checksum). Logo area stays zeroed: logo enforcement was removed.
fn base_rom() -> Vec<u8> {
  let mut rom = vec![0u8; 32 * 1024];
  rom[0x0147] = 0x00; // Mapper None
  rom[0x0148] = 0x00; // 2 banks (32 KiB)
  let mut checksum: u8 = 0;
  for &byte in &rom[0x0134..=0x014C] {
    checksum = checksum.wrapping_sub(byte).wrapping_sub(1);
  }
  rom[0x014D] = checksum;
  rom
}

fn poke(rom: &mut [u8], addr: u16, bytes: &[u8]) {
  let start = addr as usize;
  rom[start..start + bytes.len()].copy_from_slice(bytes);
}

fn run(emu: &mut Emulator, chunks: u64) {
  for _ in 0..chunks {
    emu.tick_cycles(100_000);
  }
}

/// The $FF00 select/read matrix over the bus, with Right+A held.
#[test]
fn select_read_matrix() {
  let mut rom = base_rom();
  poke(
    &mut rom,
    0x0100,
    &asm(&[
      I::LdR8N(Reg8::A, 0x20),
      I::LdhStore(0x00),
      I::LdhLoad(0x00),
      I::LdA16R(0xC000),
      I::LdR8N(Reg8::A, 0x10),
      I::LdhStore(0x00),
      I::LdhLoad(0x00),
      I::LdA16R(0xC001),
      I::LdR8N(Reg8::A, 0x00),
      I::LdhStore(0x00),
      I::LdhLoad(0x00),
      I::LdA16R(0xC002),
      I::LdR8N(Reg8::A, 0x30),
      I::LdhStore(0x00),
      I::LdhLoad(0x00),
      I::LdA16R(0xC003),
      I::Jr(-2),
    ]),
  );
  let mut emu = Emulator::new(rom);
  emu.set_button_pressed(Button::Right, true);
  emu.set_button_pressed(Button::A, true);
  run(&mut emu, 2);
  assert_eq!(emu.read(0xC000), 0xEE, "directions nibble");
  assert_eq!(emu.read(0xC001), 0xDE, "buttons nibble");
  assert_eq!(emu.read(0xC002), 0xCE, "mixed nibbles");
  assert_eq!(emu.read(0xC003), 0xFF, "deselected");
}

/// End to end: press A (buttons selected, IME=1) → joypad ISR runs,
/// acknowledges IF, and execution resumes past HALT. The handler
/// preserves AF so the resume marker survives servicing.
#[test]
fn press_services_joypad_interrupt() {
  let mut rom = base_rom();
  poke(
    &mut rom,
    0x0060,
    &asm(&[
      I::Push(Reg16::AF),
      I::LdR8N(Reg8::A, 0xAA),
      I::LdA16R(0xC002),
      I::Pop(Reg16::AF),
      I::Reti,
    ]),
  );
  poke(
    &mut rom,
    0x0100,
    &asm(&[
      I::LdRrN16(Reg16::SP, 0xDFF0),
      I::LdR8N(Reg8::A, 0x10),
      I::LdhStore(0x00), // select buttons
      I::LdR8N(Reg8::A, 0x10),
      I::LdhStore(0xFF), // IE: joypad
      I::Ei,
      I::Halt,
      I::LdR8N(Reg8::A, 0xBB),
      I::LdA16R(0xC001),
      I::Jr(-2),
    ]),
  );
  let mut emu = Emulator::new(rom);
  run(&mut emu, 1); // prologue runs, CPU halts (nothing pending yet)
  emu.set_button_pressed(Button::A, true);
  run(&mut emu, 2);
  assert_eq!(emu.read(0xC002), 0xAA, "joypad ISR did not run");
  assert_eq!(emu.read(0xC001), 0xBB, "did not resume past HALT");
  assert_eq!(emu.read(0xFF0F) & 0x10, 0, "IF not acknowledged");
}

/// Releasing a held button must not request an interrupt. The ROM phases
/// on host input: it records IF after the press edge, clears it, waits
/// for the release via the matrix, then records IF again.
#[test]
fn release_is_silent() {
  let mut rom = base_rom();
  poke(
    &mut rom,
    0x0100,
    &asm(&[
      I::LdR8N(Reg8::A, 0x10),
      I::LdhStore(0x00), // select buttons
      // wait_press:
      I::LdhLoad(0x0F),
      I::AluN(Alu::And, 0x10),
      I::JrCond(Cond::Z, -6),
      I::LdhLoad(0x0F),
      I::LdA16R(0xC001), // record IF: press edge must have fired
      I::LdR8N(Reg8::A, 0x00),
      I::LdhStore(0x0F), // clear IF
      // wait_release:
      I::LdhLoad(0x00),
      I::AluN(Alu::Cp, 0x0F),
      I::JrCond(Cond::Nz, -6),
      I::LdhLoad(0x0F),
      I::LdA16R(0xC000), // record IF: release must stay silent
      I::Jr(-2),
    ]),
  );
  let mut emu = Emulator::new(rom);
  run(&mut emu, 1); // ROM reaches wait_press
  emu.set_button_pressed(Button::A, true);
  run(&mut emu, 2); // press observed, IF cleared, ROM reaches wait_release
  emu.set_button_pressed(Button::A, false);
  run(&mut emu, 2); // release observed, IF sampled, ROM spins
  assert_ne!(
    emu.read(0xC001) & 0x10,
    0,
    "press edge did not request an interrupt"
  );
  assert_eq!(
    emu.read(0xC000) & 0x10,
    0,
    "release requested an interrupt"
  );
}
