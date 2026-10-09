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

/// Debug trace gate for `tick`. `SP_DEBUG` is read once per process so the
/// hot loop only pays for an atomic load, not an environment scan per
/// instruction.
static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

fn trace_enabled() -> bool {
  *TRACE.get_or_init(|| std::env::var("SP_DEBUG").is_ok())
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
  pub a: u8,
  pub f: Flags,
  pub b: u8,
  pub c: u8,
  pub d: u8,
  pub e: u8,
  pub h: u8,
  pub l: u8,
  pub sp: u16,
  pub pc: u16,
  pub ime: bool,
  pub ime_pending: bool,
  pub halt: bool,
  /// Set when HALT executes with IME=0 and an interrupt pending: the
  /// next fetch doesn't advance PC (HALT bug).
  pub halt_bug: bool,
  /// Count of magic breakpoints executed. `ld b,b` is a no-op real code
  /// never emits, so Mooneye's test suite uses it to signal "the test is
  /// over, read the registers". Counting it here keeps the core free of
  /// any frontend-specific notion.
  pub(crate) magic: u64,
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
  use crate::apu::{APU, APUOptions};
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
    Bus {
      joypad: Box::leak(Box::new(Joypad::new())),
      apu: Box::leak(Box::new(APU::new(APUOptions::CGB))),
      timer: Box::leak(Box::new(Timer::new())),
      serial: Box::leak(Box::new(Serial::new())),
      cartridge: Box::leak(Box::new(
        Cartridge::try_new(static_rom).expect("valid test ROM"),
      )),
      mem,
    }
  }

  fn cgb_cpu() -> CPU {
    let mut cpu = CPU::new_in_mode(SystemMode::Cgb);
    cpu.pc = 0xC000;
    cpu
  }

  #[test]
  fn stop_switches_speed_when_armed() {
    let mut bus = stopped_bus();
    bus.mem.write(0xFF4D, 0x01); // arm
    cgb_cpu().tick(&mut bus);
    assert_eq!(bus.mem.speed(), Speed::Double);
    // The handshake cleared the arm; bit 7 now reports double speed.
    assert_eq!(bus.mem.read(0xFF4D), 0xFE);
  }

  #[test]
  fn stop_without_arm_leaves_speed_alone() {
    let mut bus = stopped_bus();
    cgb_cpu().tick(&mut bus);
    assert_eq!(bus.mem.speed(), Speed::Normal);
    assert_eq!(bus.mem.read(0xFF4D), 0x7E);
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
      bus.mem.write(0xFF4D, 0x01);
      cgb_cpu().tick(&mut bus);
    }
    assert_eq!(bus.mem.speed(), Speed::Normal);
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

impl CPU {
  /// Post-boot register state, which differs by hardware mode
  /// (Gameboy Doctor reference for both; SP/PC are $FFFE/$0100 either
  /// way). Register names are single letters because the hardware
  /// names them that way.
  #[allow(clippy::many_single_char_names)]
  pub fn new_in_mode(mode: SystemMode) -> Self {
    // Post-boot-ROM register state (matches the Gameboy Doctor reference).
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

  /// A-rotate flags: Z/N/H cleared, C from the shifted-out bit.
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

  /// BIT b, v: sets Z/N/H only (C untouched).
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

  /// DAA: decimal adjust A.
  fn daa(&mut self) {
    let a = self.a;
    let c = self.f.contains(Flags::C);
    let h = self.f.contains(Flags::H);
    let n = self.f.contains(Flags::N);
    if n {
      if c {
        self.a = a.wrapping_sub(0x60);
      }
      if h {
        self.a = self.a.wrapping_sub(0x06);
      }
    } else {
      if c || a > 0x99 {
        self.a = a.wrapping_add(0x60);
      }
      if h || (a & 0x0F) > 0x09 {
        self.a = self.a.wrapping_add(0x06);
      }
    }
    // N is preserved; H is cleared.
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
  /// and LD HL,SP+r8 share one adder circuit, so they share this:
  /// computed on the low lanes with the offset as an unsigned byte,
  /// exactly as the hardware adder sees it. Clears Z and N, as both
  /// instructions do.
  fn add_sp_flags(&mut self, base: u16, offset: i8) {
    let raw = u8::from_ne_bytes(offset.to_ne_bytes());
    self.f.remove(Flags::Z | Flags::N);
    self
      .f
      .set(Flags::H, (base & 0x0F) + u16::from(raw & 0x0F) > 0x0F);
    self.f.set(Flags::C, (base & 0xFF) + u16::from(raw) > 0xFF);
  }

  /// ADD HL, rr — 16-bit add to HL; sets N=0, H/C from the 16-bit sum.
  fn add_hl(&mut self, v: u16) {
    let hl = self.hl();
    self.set_hl(hl.wrapping_add(v));
    // DMG hardware quirk: Z is *not* affected by 16-bit ADD (verified
    // against all 2844 ADD HL,rr executions in the reference logs).
    self.f.remove(Flags::N);
    let wide = u32::from(hl) + u32::from(v);
    self.f.set(
      Flags::H,
      (u32::from(hl) ^ u32::from(v) ^ wide) & 0x1000 != 0,
    );
    self.f.set(Flags::C, wide > 0xFFFF);
  }

  fn service_interrupt(&mut self, bus: &mut Bus) {
    let iflag = bus.read(0xFF0F);
    let ie = bus.read(0xFFFF);
    let pending = Interrupts::from_bits_truncate(iflag & ie);
    if pending.is_empty() {
      return;
    }
    // Lowest set bit wins; anything outside the five flags falls
    // through to the joypad vector, as before.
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
    if self.ime_pending {
      self.ime = true;
      self.ime_pending = false;
    }

    if self.halt {
      // HALT wakes when an interrupt is pending (IE and IF agree). With
      // IME=0 the interrupt is not serviced; execution simply resumes.
      // With IME=1 the interrupt is dispatched on wake, and hardware
      // does not run an instruction in between -- so neither do we.
      if (bus.read(0xFF0F) & bus.read(0xFFFF)) == 0 {
        return MCycles(1);
      }
      self.halt = false;
      if self.ime {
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
    // HALT bug: the failing fetch doesn't advance PC, so operand bytes
    // are re-read one address lower (the opcode doubles as o1).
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

    // DEBUG: trace specific opcodes (enable with SP_DEBUG=1)
    if trace_enabled() {
      let is_cb = op == 0xCB;
      let trace_op = matches!(op, 0x37 | 0x3F | 0x07 | 0x17 | 0x0F | 0x1F)
        || (is_cb && matches!(o1, 0x28..=0x3F));
      if trace_op {
        eprintln!(
          "DBG PC={:04X} op={:02X}{} A={:02X} F={:02X} B={:02X} C={:02X} D={:02X} E={:02X} H={:02X} L={:02X} SP={:04X}",
          start_pc,
          op,
          if is_cb {
            format!(" sub={o1:02X}")
          } else {
            String::new()
          },
          self.a,
          self.f.bits(),
          self.b,
          self.c,
          self.d,
          self.e,
          self.h,
          self.l,
          self.sp
        );
      }
    }

    // A bugged fetch leaves PC one short: 1-byte instructions re-execute
    // next tick (their byte is read twice); longer ones run once with
    // shifted operands.
    self.pc = start_pc
      .wrapping_add(u16::from(instr.size()))
      .wrapping_sub(u16::from(bugged));

    let mut cycles = self.exec(bus, instr);

    if trace_enabled() {
      let is_cb = op == 0xCB;
      let trace_op = matches!(op, 0x37 | 0x3F | 0x07 | 0x17 | 0x0F | 0x1F)
        || (is_cb && matches!(o1, 0x28..=0x3F));
      if trace_op {
        eprintln!(
          "DBG   -> A={:02X} F={:02X} B={:02X} C={:02X} D={:02X} E={:02X} H={:02X} L={:02X} SP={:04X} PC={:04X}",
          self.a,
          self.f.bits(),
          self.b,
          self.c,
          self.d,
          self.e,
          self.h,
          self.l,
          self.sp,
          self.pc
        );
      }
    }

    // Service the highest-priority pending interrupt, if enabled. The
    // transfer costs 5 M-cycles (2 wait + push + jump).
    if self.ime && (bus.read(0xFF0F) & bus.read(0xFFFF)) != 0 {
      self.service_interrupt(bus);
      cycles.0 += 5;
    }

    cycles
  }

  fn exec(&mut self, bus: &mut Bus, instr: Instruction) -> MCycles {
    match instr {
      // ---- flags / misc control ----
      // NOP and undefined opcodes execute as 1-byte, 4-cycle no-ops.
      Instruction::Nop | Instruction::Undefined(_) => MCycles(1),
      Instruction::Halt => {
        // HALT bug: with IME=0 and an interrupt already pending, HALT
        // exits immediately and the next fetch doesn't advance PC.
        if !self.ime && (bus.read(0xFF0F) & bus.read(0xFFFF)) != 0 {
          self.halt_bug = true;
        } else {
          self.halt = true;
        }
        MCycles(1)
      }
      Instruction::Stop => {
        self.ime = false;
        // CGB speed-switch handshake: an armed KEY1 flips the CPU
        // clock here and disarms itself. DMG ignores it (KEY1 reads
        // $FF, so it can never be armed).
        bus.mem.perform_speed_switch();
        MCycles(1)
      }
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
      // The 1-byte A-rotates always clear Z on the DMG (unlike the CB
      // rotates, which set Z from the result). N and H are cleared; C is the
      // rotated-out bit.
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
      Instruction::Jp(addr) => {
        self.jump(addr);
        MCycles(4)
      }
      Instruction::JpCond(c, addr) => {
        if c.test(self) {
          self.jump(addr);
          MCycles(4)
        } else {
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
        // BIT b,(HL) takes 12 T-cycles; all other CB (HL) ops take 16.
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
              // SWAP clears C on the DMG (SM83-unique quirk).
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
  use crate::apu::{APU, APUOptions};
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
    let mut apu = APU::new(APUOptions::DMG);
    let mut timer = Timer::new();
    let mut serial = Serial::new();
    let mut joypad = Joypad::new();
    let mut mem = Memory::new();
    let mut bus = Bus {
      joypad: &mut joypad,
      apu: &mut apu,
      timer: &mut timer,
      serial: &mut serial,
      cartridge: &mut cartridge,
      mem: &mut mem,
    };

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
