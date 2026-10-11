use bitflags::bitflags;

use crate::SystemMode;
use crate::bus::Bus;
use crate::instr::{Alu, CbOp, Cond, Instruction, Reg8, Reg16};
use crate::interrupts::Interrupts;
use crate::time::MCycles;

bitflags! {
  /// The F register's condition flags (bits 7-4). Bits 0-3 are unused.
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub struct Flags: u8 {
    const Z = 0b1000_0000;
    const N = 0b0100_0000;
    const H = 0b0010_0000;
    const C = 0b0001_0000;
  }
}

impl Cond {
  /// Evaluate a branch condition against the current flags.
  fn test(self, cpu: &CPU) -> bool {
    match self {
      Cond::Z => cpu.f.contains(Flags::Z),
      Cond::Nz => !cpu.f.contains(Flags::Z),
      Cond::C => cpu.f.contains(Flags::C),
      Cond::Nc => !cpu.f.contains(Flags::C),
    }
  }
}

pub struct CPU {
  a: u8,
  f: Flags,
  b: u8,
  c: u8,
  d: u8,
  e: u8,
  h: u8,
  l: u8,
  sp: u16,
  pc: u16,
  ime: bool,
  ime_pending: bool,
  halt: bool,
  /// Set when HALT executes with IME=0 and an interrupt pending: the
  /// next fetch doesn't advance PC (HALT bug).
  halt_bug: bool,
  /// Count of magic breakpoints executed. `ld b,b` is a no-op real code
  /// never emits, so Mooneye's test suite uses it to signal "the test is
  /// over, read the registers". Counting it here keeps the core free of
  /// any frontend-specific notion.
  magic: u64,
}

/// Shift direction for the barrel shifter ([`CPU::rot`]).
#[derive(Clone, Copy)]
enum RotDir {
  Left,
  Right,
}

#[cfg(test)]
mod stop_speed {
  use super::*;
  use crate::apu::APU;
  use crate::cartridge::Cartridge;
  use crate::joypad::Joypad;
  use crate::mem::Memory;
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

#[derive(Clone, Copy, Debug)]
pub struct CpuRegs {
  /// Program counter.
  pc: u16,
  /// Stack pointer.
  sp: u16,
  /// Accumulator.
  a: u8,
  /// Flags (`Z N H C` in bits 7-4).
  f: u8,
  /// Register B.
  b: u8,
  /// Register C.
  c: u8,
  /// Register D.
  d: u8,
  /// Register E.
  e: u8,
  /// Register H.
  h: u8,
  /// Register L.
  l: u8,
  /// Interrupt master enable.
  ime: bool,
  /// CPU halted.
  halt: bool,
}

impl CpuRegs {
  /// The `pc` register.
  #[inline]
  pub fn pc(&self) -> u16 {
    self.pc
  }

  /// The `sp` register.
  #[inline]
  pub fn sp(&self) -> u16 {
    self.sp
  }

  /// The `a` register.
  #[inline]
  pub fn a(&self) -> u8 {
    self.a
  }

  /// The `f` register.
  #[inline]
  pub fn f(&self) -> u8 {
    self.f
  }

  /// The `b` register.
  #[inline]
  pub fn b(&self) -> u8 {
    self.b
  }

  /// The `c` register.
  #[inline]
  pub fn c(&self) -> u8 {
    self.c
  }

  /// The `d` register.
  #[inline]
  pub fn d(&self) -> u8 {
    self.d
  }

  /// The `e` register.
  #[inline]
  pub fn e(&self) -> u8 {
    self.e
  }

  /// The `h` register.
  #[inline]
  pub fn h(&self) -> u8 {
    self.h
  }

  /// The `l` register.
  #[inline]
  pub fn l(&self) -> u8 {
    self.l
  }

  /// The `ime` register.
  #[inline]
  pub fn ime(&self) -> bool {
    self.ime
  }

  /// The `halt` register.
  #[inline]
  pub fn halt(&self) -> bool {
    self.halt
  }
}

impl CPU {
  /// The registers, as the host sees them.
  pub(crate) fn regs(&self) -> CpuRegs {
    CpuRegs {
      pc: self.pc,
      sp: self.sp,
      a: self.a,
      f: self.f.bits(),
      b: self.b,
      c: self.c,
      d: self.d,
      e: self.e,
      h: self.h,
      l: self.l,
      ime: self.ime,
      halt: self.halt,
    }
  }

  /// Magic breakpoints hit so far (see [`CPU::magic`] field).
  pub(crate) fn magic(&self) -> u64 {
    self.magic
  }

  /// Post-boot register state, which differs by hardware mode (Pan Docs
  /// "Power Up Sequence" "CPU registers": DMG is `A=$01 F=Z N=0 H=? C=?`,
  /// CGB is `A=$11 F=Z N=0 H=0 C=0`; SP/PC are $FFFE/$0100 either way).
  /// Register names are single letters because the hardware names them
  /// that way.
  #[allow(clippy::many_single_char_names)]
  pub fn new_in_mode(mode: SystemMode) -> Self {
    // Post-boot-ROM register state. Pan Docs "Power Up Sequence" "CPU
    // registers", corroborated by Mooneye acceptance/boot_regs-dmgABC and
    // misc/boot_regs-cgb. `a` is boot-ROM debris: the boot ROM's last act
    // is `ldh [$FF50],a`, so whatever it left in A reaches the cartridge —
    // $01 on DMG, $11 on CGB (Pan Docs "Power Up Sequence": "the A
    // register is used to write to $FF50, its value is passed to the
    // cartridge ROM"). The `h`/`c` columns below are data-dependent:
    // Pan Docs "Power Up Sequence" fn.1 says DMG's H and C are clear only
    // when the header checksum at $014D is $00, otherwise both are set.
    // So the DMG row here is the normal non-zero-checksum case.
    let (a, f, b, c, d, e, h, l) = match mode {
      SystemMode::Dmg => (
        0x01,
        Flags::Z | Flags::H | Flags::C, // post-boot: Z=1, H=1, C=1
        0x00,
        0x13,
        0x00,
        0xD8,
        0x01,
        0x4D,
      ),
      SystemMode::Cgb => (
        0x11,
        Flags::Z, // post-boot: Z=1
        0x00,
        0x00,
        0xFF,
        0x56,
        0x00,
        0x0D,
      ),
    };
    Self {
      a,
      f,
      b,
      c,
      d,
      e,
      h,
      l,
      sp: 0xFFFE,
      pc: 0x0100,
      ime: false,
      ime_pending: false,
      halt: false,
      halt_bug: false,
      magic: 0,
    }
  }

  // ============================================================
  // Micro-ops: register file
  // ============================================================

  /// 16-bit pair views. Byte order is explicit, not host-dependent:
  /// `from_be_bytes([hi, lo])` matches the `[B, C]` field order (B is
  /// always the high byte by Game Boy convention). The `_le` form with
  /// swapped elements would be equivalent; mixing them up swaps the
  /// pair, so every site below uses this same `[hi, lo]` order.
  fn bc(&self) -> u16 {
    u16::from_be_bytes([self.b, self.c])
  }

  fn de(&self) -> u16 {
    u16::from_be_bytes([self.d, self.e])
  }

  fn hl(&self) -> u16 {
    u16::from_be_bytes([self.h, self.l])
  }

  fn set_bc(&mut self, v: u16) {
    [self.b, self.c] = v.to_be_bytes();
  }

  fn set_de(&mut self, v: u16) {
    [self.d, self.e] = v.to_be_bytes();
  }

  fn set_hl(&mut self, v: u16) {
    [self.h, self.l] = v.to_be_bytes();
  }

  /// Read an 8-bit register slot. `Hl` is the memory byte at address HL —
  /// it occupies register slot 6 in the opcode encoding, sharing the value
  /// space of the true registers.
  fn get_r8(&self, bus: &Bus, r: Reg8) -> u8 {
    match r {
      Reg8::HL => bus.read(self.hl()),
      other => self.read_reg(other),
    }
  }

  /// Write an 8-bit register slot; `Hl` writes through to memory at HL.
  fn set_r8(&mut self, bus: &mut Bus, r: Reg8, v: u8) {
    match r {
      Reg8::HL => bus.write(self.hl(), v),
      other => self.write_reg(other, v),
    }
  }

  fn read_reg(&self, r: Reg8) -> u8 {
    match r {
      Reg8::B => self.b,
      Reg8::C => self.c,
      Reg8::D => self.d,
      Reg8::E => self.e,
      Reg8::H => self.h,
      Reg8::L => self.l,
      Reg8::A => self.a,
      Reg8::HL => unreachable!(),
    }
  }

  fn write_reg(&mut self, r: Reg8, v: u8) {
    match r {
      Reg8::B => self.b = v,
      Reg8::C => self.c = v,
      Reg8::D => self.d = v,
      Reg8::E => self.e = v,
      Reg8::H => self.h = v,
      Reg8::L => self.l = v,
      Reg8::A => self.a = v,
      Reg8::HL => unreachable!(),
    }
  }

  fn get_r16(&self, r: Reg16) -> u16 {
    match r {
      Reg16::BC => self.bc(),
      Reg16::DE => self.de(),
      Reg16::HL => self.hl(),
      Reg16::SP => self.sp,
      Reg16::AF => u16::from_be_bytes([self.a, self.f.bits()]),
    }
  }

  fn set_r16(&mut self, r: Reg16, v: u16) {
    match r {
      Reg16::BC => self.set_bc(v),
      Reg16::DE => self.set_de(v),
      Reg16::HL => self.set_hl(v),
      Reg16::SP => self.sp = v,
      Reg16::AF => {
        let [a, f] = v.to_be_bytes();
        self.a = a;
        self.f = Flags::from_bits_truncate(f);
      }
    }
  }

  // ============================================================
  // Micro-ops: flags
  // ============================================================

  // ============================================================
  // Micro-ops: stack
  // ============================================================

  fn push16(&mut self, bus: &mut Bus, val: u16) {
    let [hi, lo] = val.to_be_bytes();
    self.sp = self.sp.wrapping_sub(1);
    bus.write(self.sp, hi);
    self.sp = self.sp.wrapping_sub(1);
    bus.write(self.sp, lo);
  }

  fn pop16(&mut self, bus: &mut Bus) -> u16 {
    let lo = bus.read(self.sp);
    self.sp = self.sp.wrapping_add(1);
    let hi = bus.read(self.sp);
    self.sp = self.sp.wrapping_add(1);
    u16::from_be_bytes([hi, lo])
  }

  // ============================================================
  // Micro-ops: ALU on A
  // ============================================================
  fn alu_add(&mut self, v: u8) {
    let a = self.a;
    let (sum, carry) = a.overflowing_add(v);
    self.a = sum;
    self.f.set(Flags::Z, self.a == 0);
    self.f.remove(Flags::N);
    self.f.set(Flags::H, (a & 0x0F) + (v & 0x0F) > 0x0F);
    self.f.set(Flags::C, carry);
  }

  fn alu_adc(&mut self, v: u8) {
    let a = self.a;
    let carry_in = u8::from(self.f.contains(Flags::C));
    let (partial, carry1) = a.overflowing_add(v);
    let (sum, carry2) = partial.overflowing_add(carry_in);
    self.a = sum;
    self.f.set(Flags::Z, self.a == 0);
    self.f.remove(Flags::N);
    self
      .f
      .set(Flags::H, (a & 0x0F) + (v & 0x0F) + carry_in > 0x0F);
    self.f.set(Flags::C, carry1 || carry2);
  }

  fn alu_sub(&mut self, v: u8) {
    let a = self.a;
    self.a = a.wrapping_sub(v);
    self.f.set(Flags::Z, self.a == 0);
    self.f.insert(Flags::N);
    self.f.set(Flags::H, (a & 0x0F) < (v & 0x0F));
    self.f.set(Flags::C, a < v);
  }

  fn alu_sbc(&mut self, v: u8) {
    let a = self.a;
    let borrow_in = u8::from(self.f.contains(Flags::C));
    let (partial, borrow1) = a.overflowing_sub(v);
    let (diff, borrow2) = partial.overflowing_sub(borrow_in);
    self.a = diff;
    self.f.set(Flags::Z, self.a == 0);
    self.f.insert(Flags::N);
    self.f.set(Flags::H, (a & 0x0F) < (v & 0x0F) + borrow_in);
    self.f.set(Flags::C, borrow1 || borrow2);
  }

  fn alu_and(&mut self, v: u8) {
    self.a &= v;
    self.f.set(Flags::Z, self.a == 0);
    self.f.remove(Flags::N);
    self.f.insert(Flags::H);
    self.f.remove(Flags::C);
  }

  fn alu_or(&mut self, v: u8) {
    self.a |= v;
    self.f.set(Flags::Z, self.a == 0);
    self.f.remove(Flags::N | Flags::H | Flags::C);
  }

  fn alu_xor(&mut self, v: u8) {
    self.a ^= v;
    self.f.set(Flags::Z, self.a == 0);
    self.f.remove(Flags::N | Flags::H | Flags::C);
  }

  /// CP: compare A with v, set flags only.
  fn alu_cp(&mut self, v: u8) {
    let a = self.a;
    self.f.set(Flags::Z, a == v);
    self.f.insert(Flags::N);
    self.f.set(Flags::H, (a & 0x0F) < (v & 0x0F));
    self.f.set(Flags::C, a < v);
  }

  /// Apply an ALU operation to A.
  fn alu(&mut self, al: Alu, v: u8) {
    match al {
      Alu::Add => self.alu_add(v),
      Alu::Adc => self.alu_adc(v),
      Alu::Sub => self.alu_sub(v),
      Alu::Sbc => self.alu_sbc(v),
      Alu::And => self.alu_and(v),
      Alu::Xor => self.alu_xor(v),
      Alu::Or => self.alu_or(v),
      Alu::Cp => self.alu_cp(v),
    }
  }

  /// One-bit barrel shift shared by the A-rotates (RLCA/RRCA/RLA/RRA)
  /// and the CB shifts (RLC/RRC/RL/RR/SLA/SRA/SRL): the value shifts one
  /// step toward `dir`, `carry_in` enters the vacated bit, and the
  /// shifted-out bit is returned alongside the result. Pure bit math;
  /// flag contracts live in [`CPU::rot_a`] and [`CPU::rot_cb`].
  const fn barrel(v: u8, dir: RotDir, carry_in: u8) -> (u8, u8) {
    match dir {
      RotDir::Left => ((v << 1) | (carry_in & 1), (v >> 7) & 1),
      RotDir::Right => ((v >> 1) | ((carry_in & 1) << 7), v & 1),
    }
  }

  /// A-rotate flags: Z/N/H cleared and C from the shifted-out bit. This
  /// is the *legacy* rotate contract, and it is deliberately not the one
  /// [`CPU::rot_cb`] implements (Pan Docs "CPU instruction set",
  /// RLCA/RRCA/RLA/RRA rows: flags "0 0 0 C").
  fn rot_a(&mut self, v: u8, dir: RotDir, carry_in: u8) -> u8 {
    let (result, carry) = Self::barrel(v, dir, carry_in);
    self.f.remove(Flags::Z | Flags::N | Flags::H);
    self.f.set(Flags::C, carry != 0);
    result
  }

  /// CB shift flags: Z from the result, N/H cleared, C from the
  /// shifted-out bit.
  fn rot_cb(&mut self, v: u8, dir: RotDir, carry_in: u8) -> u8 {
    let (result, carry) = Self::barrel(v, dir, carry_in);
    self.f.set(Flags::Z, result == 0);
    self.f.remove(Flags::N | Flags::H);
    self.f.set(Flags::C, carry != 0);
    result
  }

  /// BIT b, v: sets Z from the tested bit, clears N, sets H, and leaves
  /// C alone (Pan Docs "CPU instruction set", BIT b3,r8 row: flags
  /// "Z 0 1 -"), so this is the one flag-setting opcode here that
  /// *sets* H rather than clearing it — everything else in the ALU
  /// clears H.
  fn test_bit(&mut self, v: u8, index: u8) {
    let mask = 1 << index;
    self.f.set(Flags::Z, (v & mask) == 0);
    self.f.remove(Flags::N);
    // H is always set by BIT on the Game Boy.
    self.f.insert(Flags::H);
    // C is untouched.
  }

  // ============================================================
  // Micro-ops: control flow
  // ============================================================

  fn jump(&mut self, addr: u16) {
    self.pc = addr;
  }

  fn call(&mut self, bus: &mut Bus, addr: u16) {
    self.push16(bus, self.pc);
    self.pc = addr;
  }

  fn ret(&mut self, bus: &mut Bus) {
    self.pc = self.pop16(bus);
  }

  fn jr(&mut self, n: i8) {
    // PC-relative jump with a signed offset, wrapping the 16-bit space.
    self.pc = self.pc.wrapping_add_signed(i16::from(n));
  }

  fn rst(&mut self, bus: &mut Bus, vector: u16) {
    self.push16(bus, self.pc);
    self.pc = vector;
  }

  // ============================================================
  // Special instructions (no clean template fit)
  // ============================================================

  /// DAA: decimal adjust A — the most-reimplemented-wrong instruction on
  /// the platform. It converts A into packed BCD after an `add`/`adc` or
  /// a `sub`/`sbc`, and the two directions are *asymmetric*: on add the
  /// corrections add and may set C, on subtract they subtract and C
  /// passes through untouched. Pan Docs "CPU instruction set" gives its
  /// flags as "Z - 0 C": Z from the final A, H always cleared, C
  /// per the tables below.
  fn daa(&mut self) {
    let a = self.a;
    let c = self.f.contains(Flags::C);
    let h = self.f.contains(Flags::H);
    let n = self.f.contains(Flags::N);
    if n {
      // After a subtraction the corrections subtract ($60 for the high
      // nibble, $06 for the low), and they never *set* C: the borrow that
      // DAA is correcting is already in C, so it is passed through below
      // rather than recomputed.
      if c {
        self.a = a.wrapping_sub(0x60);
      }
      if h {
        self.a = self.a.wrapping_sub(0x06);
      }
    } else {
      // After an add, C is set when the pre-correction A's high nibble
      // already overflowed ($99 or $FF) or when C was already set — which
      // is exactly the `||` below, evaluated against the pre-correction A.
      // The $06 correction fires on the pre-correction H and low nibble.
      if c || a > 0x99 {
        self.a = a.wrapping_add(0x60);
      }
      if h || (a & 0x0F) > 0x09 {
        self.a = self.a.wrapping_add(0x06);
      }
    }
    // N is preserved (the subtract direction must survive for a second
    // DAA); H is always cleared. The C rule above is the asymmetric
    // half: `if n { c }` keeps C as-is on subtract.
    self.f.set(Flags::Z, self.a == 0);
    self.f.remove(Flags::H);
    self.f.set(Flags::C, if n { c } else { a > 0x99 || c });
  }

  /// ADD SP, d8 — full 16-bit add (Z/N unchanged, H/C set).
  fn add_sp(&mut self, offset: i8) {
    let sp = self.sp;
    self.add_sp_flags(sp, offset);
    self.sp = sp.wrapping_add_signed(i16::from(offset));
  }

  /// H/C flags for adding a signed byte to a 16-bit base. ADD SP,d8
  /// and LD HL,SP+r8 share one adder circuit, so they share this: the
  /// flags are computed on the low lanes with the offset taken as an
  /// *unsigned* byte, exactly as the hardware adder sees it (Pan Docs
  /// "CPU instruction set", ADD SP,e8 and LD HL,SP+e8 rows). This is why
  /// H and C do not follow the sign of the offset: the offset is never
  /// sign-extended into the carry computation, so `ADD SP,$FF` sets C
  /// even though -1 is a decrement. Z and N are cleared, as both
  /// instructions do.
  fn add_sp_flags(&mut self, base: u16, offset: i8) {
    let raw = u8::from_ne_bytes(offset.to_ne_bytes());
    self.f.remove(Flags::Z | Flags::N);
    self
      .f
      .set(Flags::H, (base & 0x0F) + u16::from(raw & 0x0F) > 0x0F);
    self.f.set(Flags::C, (base & 0xFF) + u16::from(raw) > 0xFF);
  }

  /// ADD HL, rr — 16-bit add to HL; N is cleared and Z is left alone,
  /// with H from the carry out of bit 11 and C from the carry out of bit
  /// 15 (Pan Docs "CPU instruction set", ADD HL,r16 row: flags "- 0 H C").
  fn add_hl(&mut self, v: u16) {
    let hl = self.hl();
    self.set_hl(hl.wrapping_add(v));
    // Z is not affected by 16-bit ADD. This is *not* a DMG quirk and
    // there is no DMG/CGB split: Pan Docs "CPU instruction set" lists Z
    // as "-" for ADD HL,r16 on both models, and the flag row in
    // `tools/opcodes.json` agrees. (The old note about "reference logs"
    // was misleading on both counts.)
    self.f.remove(Flags::N);
    let wide = u32::from(hl) + u32::from(v);
    // Carry-into-bit-n identity: bit 12 of the three-way XOR is 1 iff
    // there is a carry into bit 12, which is the 16-bit half-carry.
    self.f.set(
      Flags::H,
      (u32::from(hl) ^ u32::from(v) ^ wide) & 0x1000 != 0,
    );
    self.f.set(Flags::C, wide > 0xFFFF);
  }

  /// Any of the five interrupt lines pending? Only bits 0-4 are
  /// hardware lines, so the check masks to them: IF's upper bits read
  /// 1 (Pan Docs "Interrupt Flags") and IE stores written high bits
  /// (Mooneye acceptance/bits/unused_hwio-GS writes $E0 to IE and
  /// expects it back), so a raw `IE & IF` byte can be nonzero with no
  /// line raised. All three call sites (HALT wake, post-instruction
  /// service, HALT-bug arm) must use this, never the raw AND.
  fn irq_pending(bus: &Bus) -> bool {
    bus.read(0xFF0F) & bus.read(0xFFFF) & 0x1F != 0
  }

  fn service_interrupt(&mut self, bus: &mut Bus) {
    let iflag = bus.read(0xFF0F);
    let ie = bus.read(0xFFFF);
    let pending = Interrupts::from_bits_truncate(iflag & ie);
    if pending.is_empty() {
      return;
    }
    // Lowest set bit wins; anything outside the five flags falls
    // through to the joypad vector. The joypad vector is $60, the same
    // slot as the RST/$60 vector and the Joypad handler every GB ROM
    // places there (Pan Docs "Interrupt Sources": VBlank $40,
    // LCD STAT $48, Timer $50, Serial $58, Joypad $60).
    let (flag, vector) = Interrupts::VECTORS
      .iter()
      .find(|(flag, _)| pending.contains(*flag))
      .map_or((Interrupts::JOYPAD, 0x60), |&(flag, vector)| (flag, vector));
    bus.write(0xFF0F, iflag & !flag.bits());
    self.ime = false;
    self.ime_pending = false;
    let pc = self.pc;
    self.push16(bus, pc);
    self.pc = vector;
  }

  // ============================================================
  // Instruction execution
  // ============================================================

  pub fn tick(&mut self, bus: &mut Bus) -> MCycles {
    // EI's one-instruction delay lands here: the pending IME set takes
    // effect only now, after the instruction that followed `ei` has run
    // (Pan Docs "Interrupts" "IME": "The effect of `ei` is delayed by one
    // instruction"). `di` clears this latch rather than racing it, which
    // is what makes `ei; di` interrupt-proof.
    if self.ime_pending {
      self.ime = true;
      self.ime_pending = false;
    }

    if self.halt {
      // HALT wakes when an interrupt is pending — that is, when IE & IF is
      // non-zero, whether or not the interrupt is *enabled* (Pan Docs
      // "HALT": "The CPU wakes up as soon as an interrupt is pending, that
      // is, when the bitwise AND of IE and IF is non-zero"). Each halted
      // tick is exactly 1 M-cycle. With IME=1 the handler dispatches at
      // wake with no instruction in between, so the fetch below is skipped
      // entirely for that tick; with IME=0 the interrupt is simply not
      // serviced and execution resumes.
      if !Self::irq_pending(bus) {
        return MCycles(1);
      }
      self.halt = false;
      if self.ime {
        // Same 5 M-cycle dispatch as the post-instruction case below, and
        // with no instruction in between (Pan Docs "Interrupts"
        // "Interrupt handling": the whole transfer "lasts 5 M-cycles").
        self.service_interrupt(bus);
        return MCycles(5);
      }
    }

    // Decode: read the opcode, then fetch exactly the operand bytes
    // the instruction needs (no phantom reads: every bus access below
    // is an access the hardware performs, which a future per-M-cycle
    // model will rely on). Length comes from a dummy-operand probe;
    // size never depends on operand values (pinned by test).
    let start_pc = self.pc;
    let op = bus.read(start_pc);

    // Magic breakpoint: `ld b,b` is a no-op real code never emits.
    if op == 0x40 {
      self.magic += 1;
    }
    // HALT bug: PC fails to increment on the failing fetch, so the byte
    // after the HALT is read twice and every later operand is fetched one
    // address lower (Pan Docs "HALT" "halt bug": "`pc` fails to be
    // normally incremented"). The behavioural authority is the wired
    // Mooneye halt_ime0_* set plus Blargg's `halt_bug.gb`; Blargg's is
    // vendored at tests/roms/blargg/halt_bug.gb but still unwired, since
    // it reports by neither serial nor cart-RAM (see its UNWIRED.md).
    let bugged = std::mem::replace(&mut self.halt_bug, false);
    let probe_len = Instruction::decode(op, [0, 0]).size();
    let (o1, o2) = if bugged {
      let o1 = bus.read(start_pc);
      let o2 = if probe_len > 1 {
        bus.read(start_pc.wrapping_add(1))
      } else {
        0
      };
      (o1, o2)
    } else {
      let o1 = if probe_len > 1 {
        bus.read(start_pc.wrapping_add(1))
      } else {
        0
      };
      let o2 = if probe_len > 2 {
        bus.read(start_pc.wrapping_add(2))
      } else {
        0
      };
      (o1, o2)
    };
    let instr = Instruction::decode(op, [o1, o2]);

    // A bugged fetch leaves PC one short: 1-byte instructions re-execute
    // next tick (their byte is read twice); longer ones run once with
    // shifted operands (Pan Docs "HALT" "halt bug": the byte after the
    // halt "is read a second time").
    self.pc = start_pc
      .wrapping_add(u16::from(instr.size()))
      .wrapping_sub(u16::from(bugged));

    let mut cycles = self.exec(bus, instr);

    // Service the highest-priority pending interrupt, if enabled. The
    // transfer costs 5 M-cycles, charged whole to whichever instruction
    // happens to be executing when the interrupt becomes pending (Pan
    // Docs "Interrupts" "Interrupt handling": two wait states, then 2
    // M-cycles to push PC, then 1 M-cycle to set PC — "The entire process
    // lasts 5 M-cycles"). Do not "tighten" this to 3 or 4: a functional
    // test that only checks *which* handler runs passes either way, while
    // Mooneye intr_timing/reti_intr_timing (and Blargg interrupt_time.gb,
    // which measures the dispatch length but is still unwired) fail.
    if self.ime && Self::irq_pending(bus) {
      self.service_interrupt(bus);
      cycles.0 += 5;
    }

    cycles
  }

  fn exec(&mut self, bus: &mut Bus, instr: Instruction) -> MCycles {
    match instr {
      // ---- flags / misc control ----
      // SIMPLIFICATION, not hardware behaviour: NOP and the eleven
      // undefined opcodes are executed as a 1-byte, 4-cycle no-op. Pan
      // Docs "CPU instruction set" lists $D3, $DB, $DD, $E3, $E4, $EB,
      // $EC, $ED, $F4, $FC and $FD as invalid opcodes that "hard-lock the
      // CPU until the console is powered off", so none of them is a plain
      // NOP, and some of them are not even one byte. Real ROMs never
      // execute these, so the model is adequate; do not trust it as exact.
      Instruction::Nop | Instruction::Undefined(_) => MCycles(1),
      Instruction::Halt => {
        // HALT bug: with IME=0 and an interrupt already pending, HALT
        // does not halt at all — it arms the HALT bug below and falls
        // through in a single M-cycle (Pan Docs "HALT": "If an interrupt
        // is pending, `halt` immediately exits ... however the 'halt bug'
        // is triggered").
        if !self.ime && Self::irq_pending(bus) {
          self.halt_bug = true;
        } else {
          self.halt = true;
        }
        MCycles(1)
      }
      // STOP: modelled here are only two things — it clears IME, and it
      // runs the CGB speed-switch handshake. Not modelled: DMG's DIV
      // reset (Pan Docs "$FF04 — DIV": DIV "is reset when executing the
      // `stop` instruction"), and the instruction's two-byte length
      // (Pan Docs "Reducing Power Consumption" "Using the STOP
      // instruction": "STOP is normally a 2-byte instruction where the
      // second byte is ignored", so `Instruction::Stop` being 1 byte here
      // is a simplification). Nor is stopping the CPU modelled, which on
      // DMG is what the instruction actually does.
      Instruction::Stop => {
        self.ime = false;
        // CGB speed-switch handshake: an armed KEY1 flips the CPU
        // clock here and disarms itself. DMG ignores it (KEY1 reads
        // $FF, so it can never be armed).
        bus.perform_speed_switch();
        MCycles(1)
      }
      // RETI returns *and* re-enables interrupts in one instruction, and
      // the IME write is immediate — unlike EI, there is no delay window
      // (Pan Docs "Interrupts" "IME": `reti` "Enables interrupts and
      // returns"). Timed at 4 M-cycles (Pan Docs "CPU instruction set",
      // RETI row: 1 16).
      Instruction::Reti => {
        self.ret(bus);
        self.ime = true;
        MCycles(4)
      }
      Instruction::Di => {
        self.ime = false;
        self.ime_pending = false;
        MCycles(1)
      }
      // EI does NOT take effect here: IME is set only after the
      // *following* instruction has run, which is what `ime_pending`
      // latches at the top of the next `tick` (Pan Docs "Interrupts"
      // "IME": "The effect of `ei` is delayed by one instruction. This
      // means that `ei` followed immediately by `di` does not allow any
      // interrupts between them."). So `ei; di` never services an
      // interrupt, and a `di` immediately after `ei` is a real idiom
      // rather than a bug. Mooneye ei_sequence and ei_timing-GS are the
      // authority; this is the easiest thing in the file to get wrong.
      Instruction::Ei => {
        self.ime_pending = true;
        MCycles(1)
      }
      Instruction::Daa => {
        self.daa();
        MCycles(1)
      }
      Instruction::Cpl => {
        self.a = !self.a;
        // Z is unchanged; N and H are set; C is untouched.
        self.f.insert(Flags::N | Flags::H);
        MCycles(1)
      }
      Instruction::Scf => {
        // Z is unchanged on the DMG; only N and H are cleared and C set.
        self.f.remove(Flags::N | Flags::H);
        self.f.insert(Flags::C);
        MCycles(1)
      }
      Instruction::Ccf => {
        // Z is unchanged; N and H are cleared; C is complemented (not cleared).
        self.f.remove(Flags::N | Flags::H);
        self.f.set(Flags::C, !self.f.contains(Flags::C));
        MCycles(1)
      }

      // ---- loads / stores ----
      Instruction::LdRrN16(rr, v) => {
        self.set_r16(rr, v);
        MCycles(3)
      }
      Instruction::LdR8N(r, v) => {
        self.set_r8(bus, r, v);
        if r == Reg8::HL {
          MCycles(3)
        } else {
          MCycles(2)
        }
      }
      Instruction::LdR8R8(d, s) => {
        let v = self.get_r8(bus, s);
        self.set_r8(bus, d, v);
        if d == Reg8::HL || s == Reg8::HL {
          MCycles(2)
        } else {
          MCycles(1)
        }
      }
      Instruction::LdA16Sp(addr) => {
        let [lo, hi] = self.sp.to_le_bytes();
        bus.write(addr, lo);
        bus.write(addr.wrapping_add(1), hi);
        MCycles(5)
      }
      Instruction::LdRA16(addr) => {
        self.a = bus.read(addr);
        MCycles(4)
      }
      Instruction::LdA16R(addr) => {
        bus.write(addr, self.a);
        MCycles(4)
      }
      Instruction::LdBCA => {
        bus.write(self.bc(), self.a);
        MCycles(2)
      }
      Instruction::LdDEA => {
        bus.write(self.de(), self.a);
        MCycles(2)
      }
      Instruction::LdABC => {
        self.a = bus.read(self.bc());
        MCycles(2)
      }
      Instruction::LdADE => {
        self.a = bus.read(self.de());
        MCycles(2)
      }
      Instruction::LdHlIncA => {
        let hl = self.hl();
        bus.write(hl, self.a);
        self.set_hl(hl.wrapping_add(1));
        MCycles(2)
      }
      Instruction::LdAHlInc => {
        let hl = self.hl();
        self.a = bus.read(hl);
        self.set_hl(hl.wrapping_add(1));
        MCycles(2)
      }
      Instruction::LdHlDecA => {
        let hl = self.hl();
        bus.write(hl, self.a);
        self.set_hl(hl.wrapping_sub(1));
        MCycles(2)
      }
      Instruction::LdAHlDec => {
        let hl = self.hl();
        self.a = bus.read(hl);
        self.set_hl(hl.wrapping_sub(1));
        MCycles(2)
      }
      Instruction::LdhStore(n) => {
        bus.write(0xFF00 + u16::from(n), self.a);
        MCycles(3)
      }
      Instruction::LdhLoad(n) => {
        self.a = bus.read(0xFF00 + u16::from(n));
        MCycles(3)
      }
      Instruction::LdhCStore => {
        bus.write(0xFF00 + u16::from(self.c), self.a);
        MCycles(2)
      }
      Instruction::LdhCLoad => {
        self.a = bus.read(0xFF00 + u16::from(self.c));
        MCycles(2)
      }

      // ---- ALU ----
      Instruction::AluR8(al, r) => {
        let v = self.get_r8(bus, r);
        self.alu(al, v);
        if r == Reg8::HL {
          MCycles(2)
        } else {
          MCycles(1)
        }
      }
      Instruction::AluN(al, v) => {
        self.alu(al, v);
        MCycles(2)
      }

      // ---- A rotates (1 byte each) ----
      // The 1-byte A-rotates always clear Z, unconditionally — unlike the
      // CB rotates, which set Z from the result (Pan Docs "CPU instruction
      // set", RLCA/RRCA/RLA/RRA rows: flags "0 0 0 C", so Z, N and H are
      // always 0 and C is the bit rotated out). This asymmetry is not
      // DMG-specific; it is the Z80-compatible legacy behaviour these four
      // opcodes keep. Blargg cpu_instrs 01-special asserts the row
      // per-rotate; the `tools/opcodes.json` flag table pins it too.
      Instruction::Rlca => {
        let v = self.a;
        self.a = self.rot_a(v, RotDir::Left, (v >> 7) & 1);
        MCycles(1)
      }
      Instruction::Rrca => {
        let v = self.a;
        self.a = self.rot_a(v, RotDir::Right, v & 1);
        MCycles(1)
      }
      Instruction::Rla => {
        let v = self.a;
        let carry = u8::from(self.f.contains(Flags::C));
        self.a = self.rot_a(v, RotDir::Left, carry);
        MCycles(1)
      }
      Instruction::Rra => {
        let v = self.a;
        let carry = u8::from(self.f.contains(Flags::C));
        self.a = self.rot_a(v, RotDir::Right, carry);
        MCycles(1)
      }

      // ---- control flow ----
      // Conditional branches cost different amounts depending on the
      // outcome, and the asymmetry is one M-cycle at the low end, not
      // three or four (Pan Docs "CPU instruction set", the "N/M" timing
      // rows; the gb-opcodes optables footnote states the first number is
      // the one with the condition true). Not-taken costs: JP cc 3 vs 4,
      // JR cc 2 vs 3, RET cc 2 vs 5, CALL cc 3 vs 6. An implementation
      // that charges the taken cost in both arms still boots games but
      // drifts; Mooneye jp_cc/call_cc/ret_cc timing are the checks.
      Instruction::Jp(addr) => {
        self.jump(addr);
        MCycles(4)
      }
      Instruction::JpCond(c, addr) => {
        if c.test(self) {
          self.jump(addr);
          MCycles(4)
        } else {
          // Not taken (Pan Docs "CPU instruction set", JP cc,a16 row:
          // "3 16/12"); the operand fetch is the only work done.
          MCycles(3)
        }
      }
      Instruction::JpHl => {
        self.jump(self.hl());
        MCycles(1)
      }
      Instruction::Call(addr) => {
        self.call(bus, addr);
        MCycles(6)
      }
      Instruction::CallCond(c, addr) => {
        if c.test(self) {
          self.call(bus, addr);
          MCycles(6)
        } else {
          // Not taken (Pan Docs "CPU instruction set", CALL cc,a16 row:
          // "3 24/12"): condition test plus the operand fetch, no stack.
          MCycles(3)
        }
      }
      Instruction::Ret => {
        self.ret(bus);
        MCycles(4)
      }
      Instruction::RetCond(c) => {
        if c.test(self) {
          self.ret(bus);
          MCycles(5)
        } else {
          // Not taken (Pan Docs "CPU instruction set", RET cc row:
          // "1 20/8"), so 2 M-cycles — the condition test is not paired
          // with an operand fetch the way JP cc and CALL cc are, which is
          // why it is 2 and not 3.
          MCycles(2)
        }
      }
      Instruction::Rst(v) => {
        self.rst(bus, v.into());
        MCycles(4)
      }
      Instruction::Jr(n) => {
        self.jr(n);
        MCycles(3)
      }
      Instruction::JrCond(c, n) => {
        if c.test(self) {
          self.jr(n);
          MCycles(3)
        } else {
          MCycles(2)
        }
      }

      // ---- 16-bit register ops ----
      Instruction::Push(rr) => {
        self.push16(bus, self.get_r16(rr));
        MCycles(4)
      }
      Instruction::Pop(rr) => {
        let v = self.pop16(bus);
        self.set_r16(rr, v);
        MCycles(3)
      }
      Instruction::AddHl(rr) => {
        self.add_hl(self.get_r16(rr));
        MCycles(2)
      }
      Instruction::IncRr(rr) => {
        let v = self.get_r16(rr);
        self.set_r16(rr, v.wrapping_add(1));
        MCycles(2)
      }
      Instruction::DecRr(rr) => {
        let v = self.get_r16(rr);
        self.set_r16(rr, v.wrapping_sub(1));
        MCycles(2)
      }
      Instruction::LdSpHl => {
        self.sp = self.hl();
        MCycles(2)
      }
      Instruction::LdHlSpR8(n) => {
        let sp = self.sp;
        self.add_sp_flags(sp, n);
        self.set_hl(sp.wrapping_add_signed(i16::from(n)));
        MCycles(3)
      }
      Instruction::AddSp(n) => {
        self.add_sp(n);
        MCycles(4)
      }

      // ---- 8-bit inc/dec (r may be (HL)) ----
      Instruction::IncR8(r) => {
        let v = self.get_r8(bus, r);
        let r2 = v.wrapping_add(1);
        self.f.set(Flags::Z, r2 == 0);
        self.f.remove(Flags::N);
        self.f.set(Flags::H, (v & 0x0F) == 0x0F);
        // C is untouched.
        self.set_r8(bus, r, r2);
        if r == Reg8::HL {
          MCycles(3)
        } else {
          MCycles(1)
        }
      }
      Instruction::DecR8(r) => {
        let v = self.get_r8(bus, r);
        let r2 = v.wrapping_sub(1);
        self.f.set(Flags::Z, r2 == 0);
        self.f.insert(Flags::N);
        // Half-borrow reads clearer as a nibble test than as
        // `trailing_zeros`; the mask is the specification here.
        #[allow(clippy::verbose_bit_mask)]
        self.f.set(Flags::H, (v & 0x0F) == 0);
        // C is untouched.
        self.set_r8(bus, r, r2);
        if r == Reg8::HL {
          MCycles(3)
        } else {
          MCycles(1)
        }
      }

      // ---- CB prefix (r may be (HL)) ----
      Instruction::Cb(cb, r) => {
        let v = self.get_r8(bus, r);
        // BIT b,(HL) takes 12 T-cycles; all other CB (HL) ops take 16
        // (Pan Docs CB-prefix opcode table: "BIT 0,[HL] 2 12" next to
        // "RLC [HL] 2 16", "SWAP [HL] 2 16", "SET 0,[HL] 2 16"). BIT is
        // cheaper because it does not write the byte back.
        let is_bit = matches!(cb, CbOp::Bit(_));
        if let CbOp::Bit(b) = cb {
          self.test_bit(v, b);
        } else {
          let out = match cb {
            CbOp::Rlc => self.rot_cb(v, RotDir::Left, (v >> 7) & 1),
            CbOp::Rrc => self.rot_cb(v, RotDir::Right, v & 1),
            CbOp::Rl => {
              let carry = u8::from(self.f.contains(Flags::C));
              self.rot_cb(v, RotDir::Left, carry)
            }
            CbOp::Rr => {
              let carry = u8::from(self.f.contains(Flags::C));
              self.rot_cb(v, RotDir::Right, carry)
            }
            CbOp::Sla => self.rot_cb(v, RotDir::Left, 0),
            // C receives the shifted-out bit; bit 7 is preserved by
            // feeding it back in as the carry.
            CbOp::Sra => self.rot_cb(v, RotDir::Right, (v >> 7) & 1),
            CbOp::Swap => {
              // SWAP clears C rather than setting it from a shifted-out
              // bit, unlike every other rotate/shift here (Pan Docs "CPU
              // instruction set", SWAP r8 row: flags "Z 0 0 0"). That
              // "0" in the last column is deliberate, not a typo: the
              // nibble exchange is not a rotate in the carry sense.
              let r2 = v.rotate_left(4);
              self.f.set(Flags::Z, r2 == 0);
              self.f.remove(Flags::N | Flags::H | Flags::C);
              r2
            }
            CbOp::Srl => self.rot_cb(v, RotDir::Right, 0),
            // SET and RES affect no flags.
            CbOp::Set(b) => v | (1 << b),
            CbOp::Res(b) => v & !(1 << b),
            CbOp::Bit(_) => unreachable!(),
          };
          self.set_r8(bus, r, out);
        }
        if r == Reg8::HL {
          if is_bit { MCycles(3) } else { MCycles(4) }
        } else {
          MCycles(2)
        }
      }
    }
  }

  /// Snapshot the register file into a portable, plain-data copy.
  ///
  /// Lives here, in the module that owns the fields, so the snapshot can
  /// read private state without anything being widened to `pub`: `Flags`
  /// becomes its raw bits and every other field is copied verbatim.
  pub(crate) fn snapshot(&self) -> CpuSaveState {
    CpuSaveState {
      a: self.a,
      f: self.f.bits(),
      b: self.b,
      c: self.c,
      d: self.d,
      e: self.e,
      h: self.h,
      l: self.l,
      sp: self.sp,
      pc: self.pc,
      ime: self.ime,
      ime_pending: self.ime_pending,
      halt: self.halt,
      halt_bug: self.halt_bug,
      magic: self.magic,
    }
  }

  /// Restore the register file from a snapshot. `magic` (the Mooneye
  /// breakpoint counter) is restored too, so a state taken mid-suite keeps
  /// counting from where it was.
  pub(crate) fn restore(&mut self, state: &CpuSaveState) {
    self.a = state.a;
    self.f = Flags::from_bits_truncate(state.f);
    self.b = state.b;
    self.c = state.c;
    self.d = state.d;
    self.e = state.e;
    self.h = state.h;
    self.l = state.l;
    self.sp = state.sp;
    self.pc = state.pc;
    self.ime = state.ime;
    self.ime_pending = state.ime_pending;
    self.halt = state.halt;
    self.halt_bug = state.halt_bug;
    self.magic = state.magic;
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
  use crate::mem::Memory;
  use crate::serial::Serial;
  use crate::timer::Timer;

  include!("opcode_flags_table.rs");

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

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct CpuSaveState {
  a: u8,
  f: u8,
  b: u8,
  c: u8,
  d: u8,
  e: u8,
  h: u8,
  l: u8,
  sp: u16,
  pc: u16,
  ime: bool,
  ime_pending: bool,
  halt: bool,
  halt_bug: bool,
  magic: u64,
}
