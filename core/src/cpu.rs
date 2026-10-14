use bitflags::bitflags;

use crate::SystemMode;
use crate::bus::Bus;
use crate::instr::{Alu, CbOp, Cond, Instruction, Reg8, Reg16};
#[cfg(test)]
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

mod alu;
// The legacy instruction path is the reference for the micro-op oracle. It is
// compiled for tests only (phase 5 of the micro-op plan).
#[cfg(test)]
mod exec;
#[cfg(test)]
mod flow;
#[cfg(test)]
mod interrupts;
mod micro;
mod step;
#[cfg(test)]
mod step_tests;
mod regs;
#[cfg(test)]
mod tests;

impl Cond {
  /// Evaluate a branch condition against the current flags.
  #[cfg(test)]
  fn test(self, cpu: &CPU) -> bool {
    match self {
      Cond::Z => cpu.f.contains(Flags::Z),
      Cond::Nz => !cpu.f.contains(Flags::Z),
      Cond::C => cpu.f.contains(Flags::C),
      Cond::Nc => !cpu.f.contains(Flags::C),
    }
  }
}

#[allow(clippy::struct_excessive_bools, clippy::upper_case_acronyms)] // CPU flags and name follow the hardware.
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
  /// Set by an undefined opcode: the CPU has hung, and nothing but a reset
  /// restarts it (Pan Docs "CPU Instruction Set": the undefined opcodes
  /// "hard-lock the CPU").
  locked: bool,
  /// M-cycles left in the HALT that follows a speed switch.
  switch_halt: u32,
  /// An instruction part-way through its micro-op table, between M-cycles.
  in_flight: Option<step::InFlight>,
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
      locked: false,
      switch_halt: 0,
      in_flight: None,
      magic: 0,
    }
  }

  // ============================================================
  // Micro-ops: ALU on A
  // ============================================================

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

  // ============================================================
  // Instruction execution
  // ============================================================

  #[cfg(test)]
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
    // Read only the operand bytes this instruction uses. The opcode is
    // already read above, so the operands start at PC+1, or at PC itself on
    // the bugged fetch (PC did not move).
    let operand_pc = if bugged {
      start_pc
    } else {
      start_pc.wrapping_add(1)
    };
    let o1 = if probe_len > 1 {
      bus.read(operand_pc)
    } else {
      0
    };
    let o2 = if probe_len > 2 {
      bus.read(operand_pc.wrapping_add(1))
    } else {
      0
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

  /// Snapshot the register file into a portable, plain-data copy.
  ///
  /// Lives here, in the module that owns the fields, so the snapshot can
  /// read private state without anything being widened to `pub`: `Flags`
  /// becomes its raw bits and every other field is copied verbatim.
  pub(crate) fn snapshot(&self) -> CpuSaveState {
    // Saves happen at instruction boundaries only (phase 3 keeps them there).
    debug_assert!(self.in_flight.is_none(), "snapshot taken mid-instruction");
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
      locked: self.locked,
      switch_halt: self.switch_halt,
      magic: self.magic,
    }
  }

  /// Restore the register file from a snapshot. `magic` (the Mooneye
  /// breakpoint counter) is restored too, so a state taken mid-suite keeps
  /// counting from where it was.
  pub(crate) fn restore(&mut self, state: &CpuSaveState) {
    self.in_flight = None;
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
    self.locked = state.locked;
    self.switch_halt = state.switch_halt;
    self.magic = state.magic;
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
  locked: bool,
  switch_halt: u32,
  magic: u64,
}
