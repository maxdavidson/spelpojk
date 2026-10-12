//! Synthetic interrupt tests: dispatch vectors/priority, HALT wake
//! behavior, the HALT bug, and EI timing.
//!
//! Programs are assembled from `Instruction` values (see `instr.rs`)
//! instead of hand-written bytes; results are observed in WRAM through
//! `Engine::read`. Each vector handler is
//! `LD A,mark; LD (mem),A; RETI` (6 bytes; vectors are 8 apart).

use crate::Engine;
use crate::instr::{Alu, Cond, Instruction, Reg8, Reg16};

/// Assemble a program into bytes.
fn asm(program: &[Instruction]) -> Vec<u8> {
  program.iter().flat_map(Instruction::encoding).collect()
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

/// `LD A,val; LD (mem),A; RETI` handler at `vector`.
fn handler(vector: u16, val: u8, mem: u16) -> (u16, Vec<u8>) {
  (
    vector,
    asm(&[
      Instruction::LdR8N(Reg8::A, val),
      Instruction::LdA16R(mem),
      Instruction::Reti,
    ]),
  )
}

fn run(emu: &mut Engine, chunks: u64) {
  for _ in 0..chunks {
    emu.tick_cycles(100_000);
  }
}

/// Servo check: servicing must clear the IF bit, return past the
/// interrupted instruction, and leave IME clear.
#[test]
fn dispatch_vectors() {
  // (IF/IE bit, vector, handler marker). Vectors are the fixed low-memory
  // table slots $40/$48/$50/$58/$60.
  for (bit, vector, mark) in [
    (0x01u8, 0x40u16, 0x11u8),
    (0x02, 0x48, 0x22),
    (0x04, 0x50, 0x33),
    (0x08, 0x58, 0x44),
    (0x10, 0x60, 0x55),
  ] {
    let mut rom = base_rom();
    let (addr, code) = handler(vector, mark, 0xC000);
    poke(&mut rom, addr, &code);
    poke(
      &mut rom,
      0x0100,
      &asm(&[
        Instruction::Di,
        Instruction::LdRrN16(Reg16::SP, 0xDFF0),
        Instruction::LdR8N(Reg8::A, bit),
        Instruction::LdhStore(0x0F), // IF
        Instruction::LdR8N(Reg8::A, bit),
        Instruction::LdhStore(0xFF), // IE
        Instruction::Ei,
        Instruction::Nop, // service lands here
        Instruction::LdR8N(Reg8::A, 0xBB),
        Instruction::LdA16R(0xC001),
        Instruction::Jr(-2),
      ]),
    );
    let mut emu = Engine::new(rom);
    run(&mut emu, 2);
    assert_eq!(
      emu.read(0xC000),
      mark,
      "vector {vector:#04X} was not serviced"
    );
    assert_eq!(
      emu.read(0xC001),
      0xBB,
      "vector {vector:#04X} did not return past the interruption"
    );
    assert_eq!(
      emu.read(0xFF0F) & bit,
      0,
      "vector {vector:#04X} did not acknowledge IF"
    );
  }
}

/// With all five interrupts pending, VBLANK (lowest bit) must win. The
/// other handlers spin forever, so any priority inversion hangs without
/// writing the marker.
#[test]
fn priority_vblank_first() {
  let mut rom = base_rom();
  let (addr, code) = handler(0x40, 0x01, 0xC000);
  poke(&mut rom, addr, &code);
  for v in [0x48u16, 0x50, 0x58, 0x60] {
    // JP to self: spins if (incorrectly) serviced.
    poke(&mut rom, v, &asm(&[Instruction::Jp(v)]));
  }
  poke(
    &mut rom,
    0x0100,
    &asm(&[
      Instruction::LdRrN16(Reg16::SP, 0xDFF0),
      Instruction::LdR8N(Reg8::A, 0x1F),
      Instruction::LdhStore(0x0F), // IF: all five
      Instruction::LdR8N(Reg8::A, 0x1F),
      Instruction::LdhStore(0xFF), // IE: all five
      Instruction::Ei,
      Instruction::Nop,
      Instruction::Jr(-2),
    ]),
  );
  let mut emu = Engine::new(rom);
  run(&mut emu, 3);
  assert_eq!(
    emu.read(0xC000),
    0x01,
    "VBLANK was not serviced first with all interrupts pending"
  );
}

/// HALT with IME=1 wakes and services before the next instruction.
#[test]
fn halt_wake_services_with_ime() {
  let mut rom = base_rom();
  let (addr, code) = handler(0x40, 0xAA, 0xC000);
  poke(&mut rom, addr, &code);
  poke(
    &mut rom,
    0x0100,
    &asm(&[
      Instruction::LdRrN16(Reg16::SP, 0xDFF0),
      Instruction::LdR8N(Reg8::A, 0x01),
      Instruction::LdhStore(0x0F), // IF: VBLANK
      Instruction::LdR8N(Reg8::A, 0x01),
      Instruction::LdhStore(0xFF), // IE: VBLANK
      Instruction::Ei,
      Instruction::Halt,
      Instruction::LdR8N(Reg8::A, 0xBB),
      Instruction::LdA16R(0xC001),
      Instruction::Jr(-2),
    ]),
  );
  let mut emu = Engine::new(rom);
  run(&mut emu, 3);
  assert_eq!(emu.read(0xC000), 0xAA, "VBLANK was not serviced on wake");
  assert_eq!(emu.read(0xC001), 0xBB, "did not resume past HALT");
  assert_eq!(emu.read(0xFF0F) & 0x01, 0, "IF not acknowledged");
}

/// EI; HALT with an interrupt already pending: IME rises at the HALT, so
/// HALT dispatches at once and must not leave the `halt` latch set. The
/// old bug froze the CPU at the vector until the next interrupt.
///
/// The source is JOYPAD (vector $60), which no device raises, so nothing
/// but the stuck halt could wake the CPU. VBLANK would not do: the PPU
/// raises it within a frame, which masks the bug.
#[test]
fn halt_with_pending_ime1_dispatches_without_freezing() {
  let mut rom = base_rom();
  let (addr, code) = handler(0x60, 0xAA, 0xC000);
  poke(&mut rom, addr, &code);
  poke(
    &mut rom,
    0x0100,
    &asm(&[
      Instruction::LdRrN16(Reg16::SP, 0xDFF0),
      Instruction::LdR8N(Reg8::A, 0x10),
      Instruction::LdhStore(0x0F), // IF: JOYPAD
      Instruction::LdhStore(0xFF), // IE: JOYPAD
      Instruction::Ei,             // IME rises at the HALT below
      Instruction::Halt,
      Instruction::LdR8N(Reg8::A, 0xBB),
      Instruction::LdA16R(0xC001),
      Instruction::Jr(-2),
    ]),
  );
  let mut emu = Engine::new(rom);
  run(&mut emu, 3);
  assert_eq!(emu.read(0xC000), 0xAA, "pending JOYPAD was not dispatched");
  assert_eq!(emu.read(0xC001), 0xBB, "CPU stayed halted after dispatch");
}

/// HALT with IME=0 wakes on (IE & IF) but must not service. The handler
/// writes a tripwire that must stay clear.
#[test]
fn halt_wake_ime0_does_not_service() {
  let mut rom = base_rom();
  let (addr, code) = handler(0x40, 0xAA, 0xC002);
  poke(&mut rom, addr, &code);
  poke(
    &mut rom,
    0x0100,
    &asm(&[
      Instruction::LdRrN16(Reg16::SP, 0xDFF0),
      Instruction::LdR8N(Reg8::A, 0x00),
      Instruction::LdhStore(0x0F), // IF: clear; nothing pending at HALT
      Instruction::LdR8N(Reg8::A, 0x01),
      Instruction::LdhStore(0xFF), // IE: VBLANK
      Instruction::Halt, // VBLANK arrives from the PPU ~one frame later
      Instruction::LdR8N(Reg8::A, 0xBB),
      Instruction::LdA16R(0xC001),
      Instruction::Jr(-2),
    ]),
  );
  let mut emu = Engine::new(rom);
  run(&mut emu, 3);
  assert_eq!(emu.read(0xC001), 0xBB, "did not wake and resume past HALT");
  assert_eq!(emu.read(0xC002), 0x00, "interrupt was serviced with IME=0");
}

/// HALT bug: `HALT; INC (HL)` with IME=0 and a pending interrupt runs the
/// 1-byte instruction twice (its byte is read twice).
#[test]
fn halt_bug_double_executes() {
  let mut rom = base_rom();
  poke(
    &mut rom,
    0x0100,
    &asm(&[
      Instruction::LdRrN16(Reg16::HL, 0xC010),
      Instruction::LdR8N(Reg8::A, 0x01),
      Instruction::LdhStore(0x0F), // IF: VBLANK pending
      Instruction::LdR8N(Reg8::A, 0x01),
      Instruction::LdhStore(0xFF), // IE: VBLANK
      Instruction::Halt,           // IME=0, pending: triggers the bug, no halt
      Instruction::IncR8(Reg8::HL),
      Instruction::Jr(-2),
    ]),
  );
  let mut emu = Engine::new(rom);
  run(&mut emu, 2);
  assert_eq!(
    emu.read(0xC010),
    0x02,
    "INC (HL) did not execute twice under the HALT bug"
  );
}

/// HALT bug, multi-byte form: `HALT; LD (HL),$34` loads the opcode byte
/// itself ($36), then the intended operand executes as `INC (HL)`
/// ($36 -> $37).
#[test]
fn halt_bug_shifted_operand() {
  let mut rom = base_rom();
  poke(
    &mut rom,
    0x0100,
    &asm(&[
      Instruction::LdRrN16(Reg16::HL, 0xC010),
      Instruction::LdR8N(Reg8::A, 0x01),
      Instruction::LdhStore(0x0F), // IF: VBLANK pending
      Instruction::LdR8N(Reg8::A, 0x01),
      Instruction::LdhStore(0xFF), // IE: VBLANK
      Instruction::Halt,           // IME=0, pending: triggers the bug, no halt
      Instruction::LdR8N(Reg8::HL, 0x34),
      Instruction::Jr(-2),
    ]),
  );
  let mut emu = Engine::new(rom);
  run(&mut emu, 2);
  assert_eq!(
    emu.read(0xC010),
    0x37,
    "shifted-operand behavior mismatch under the HALT bug"
  );
}

/// EI takes effect one instruction later: `EI; DI` with a pending
/// interrupt must not service; a later `EI; NOP` must.
#[test]
fn ei_delay() {
  let mut rom = base_rom();
  let (addr, code) = handler(0x40, 0xAA, 0xC000);
  poke(&mut rom, addr, &code);
  poke(
    &mut rom,
    0x0100,
    &asm(&[
      Instruction::LdRrN16(Reg16::SP, 0xDFF0),
      Instruction::LdR8N(Reg8::A, 0x01),
      Instruction::LdhStore(0x0F), // IF: VBLANK pending
      Instruction::LdR8N(Reg8::A, 0x01),
      Instruction::LdhStore(0xFF), // IE: VBLANK
      Instruction::Ei,
      Instruction::Di, // wins: nothing may service between them
      Instruction::LdRA16(0xC000),
      Instruction::AluN(Alu::Cp, 0xAA), // expect mismatch: Z=0
      Instruction::JrCond(Cond::Nz, 2), // correct path
      Instruction::Jr(-2), // wrong path: serviced too early, hang here
      // ok1:
      Instruction::Ei,
      Instruction::Nop, // service lands here
      Instruction::LdR8N(Reg8::A, 0xBB),
      Instruction::LdA16R(0xC001),
      Instruction::Jr(-2),
    ]),
  );
  let mut emu = Engine::new(rom);
  run(&mut emu, 3);
  assert_eq!(
    emu.read(0xC000),
    0xAA,
    "interrupt was not serviced after EI; NOP"
  );
  assert_eq!(
    emu.read(0xC001),
    0xBB,
    "EI; DI serviced too early (or never returned)"
  );
}
