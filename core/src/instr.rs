//! The Game Boy instruction set as a typed enum.
//!
//! `Instruction` is the single source of truth for what an opcode means:
//! the CPU executes it, and `Display` renders its canonical mnemonic.
//! Because both derive from the same decoded value, the executor and the
//! disassembler can never drift apart.
//!
//! `decode` is exhaustive over all 256 base opcodes (and the 256 CB
//! sub-opcodes) — there is no catch-all arm, so a missing mapping is a
//! compile error, not a runtime surprise. The mapping was generated from
//! `tools/opcodes.json` (lmmendes/game-boy-opcodes) and is pinned by
//! `tests/opcode_reference.rs` for all 512 opcodes.

use std::fmt;

/// 8-bit register slots, in the canonical `rrr` encoding order.
///
/// `Hl` is the memory byte at address HL: it occupies register slot 6 in
/// the opcode encoding, sharing the same value space as the true registers
/// (B, C, D, E, H, L, A).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reg8 {
  B,
  C,
  D,
  E,
  H,
  L,
  HL,
  A,
}

/// 16-bit register pairs. `AF` is a virtual pair (F's low nibble is unused).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reg16 {
  BC,
  DE,
  HL,
  SP,
  AF,
}

/// ALU operations on A.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Alu {
  Add,
  Adc,
  Sub,
  Sbc,
  And,
  Xor,
  Or,
  Cp,
}

/// Conditions for JP / CALL / RET / JR.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cond {
  Nz,
  Z,
  Nc,
  C,
}

/// CB-prefix operations. Rotates/shifts for sub-opcodes 0x00-0x3F,
/// SET/RES/BIT for 0x40-0xFF.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CbOp {
  Rlc,
  Rrc,
  Rl,
  Rr,
  Sla,
  Sra,
  Swap,
  Srl,
  Set(u8),
  Bit(u8),
  Res(u8),
}

/// Every Game Boy instruction, with its decoded operands.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Instruction {
  Nop,
  /// Undefined opcode (not valid on hardware). Carries the opcode byte.
  /// Executes as a 1-byte, 4-cycle no-op, like real hardware.
  Undefined(u8),
  Halt,
  Stop,
  Reti,
  Di,
  Ei,
  Daa,
  Cpl,
  Scf,
  Ccf,

  /// LD rr, n16
  LdRrN16(Reg16, u16),
  /// LD r, n8 (r may be (HL))
  LdR8N(Reg8, u8),
  /// LD r, m (both may be (HL))
  LdR8R8(Reg8, Reg8),
  /// LD (a16), SP
  LdA16Sp(u16),
  /// LD A, (a16)
  LdRA16(u16),
  /// LD (a16), A
  LdA16R(u16),
  /// LD (BC), A
  LdBCA,
  /// LD (DE), A
  LdDEA,
  /// LD A, (BC)
  LdABC,
  /// LD A, (DE)
  LdADE,
  /// LD (HL+), A — store, then HL += 1
  LdHlIncA,
  /// LD A, (HL+) — load, then HL += 1
  LdAHlInc,
  /// LD (HL-), A — store, then HL -= 1
  LdHlDecA,
  /// LD A, (HL-) — load, then HL -= 1
  LdAHlDec,
  /// LD (0xFF00+n), A
  LdhStore(u8),
  /// LD A, (0xFF00+n)
  LdhLoad(u8),
  /// LD (0xFF00+C), A
  LdhCStore,
  /// LD A, (0xFF00+C)
  LdhCLoad,

  /// ALU op A, r (r may be (HL))
  AluR8(Alu, Reg8),
  /// ALU op A, n
  AluN(Alu, u8),

  /// RLCA — rotate A left through carry
  Rlca,
  /// RRCA — rotate A right through carry
  Rrca,
  /// RLA — rotate A left through carry
  Rla,
  /// RRA — rotate A right through carry
  Rra,

  Jp(u16),
  JpCond(Cond, u16),
  JpHl,
  Call(u16),
  CallCond(Cond, u16),
  Ret,
  RetCond(Cond),
  Rst(u8),
  Jr(i8),
  JrCond(Cond, i8),

  Push(Reg16),
  Pop(Reg16),
  AddHl(Reg16),
  IncRr(Reg16),
  DecRr(Reg16),
  /// LD SP, HL
  LdSpHl,
  /// LD HL, SP + r8 (signed)
  LdHlSpR8(i8),
  /// ADD SP, r8 (signed)
  AddSp(i8),

  IncR8(Reg8),
  DecR8(Reg8),

  Cb(CbOp, Reg8),
}

/// `rrr` encoding: B, C, D, E, H, L, (HL), A.
/// Variant order matches the encoding, so `REG8[i]` is the register for rrr=i.
const REG8: [Reg8; 8] = [
  Reg8::B,
  Reg8::C,
  Reg8::D,
  Reg8::E,
  Reg8::H,
  Reg8::L,
  Reg8::HL,
  Reg8::A,
];

/// ALU selector order for both `ALU A,r` (bits 5-3) and `ALU A,n` (bits 5-4).
const ALU: [Alu; 8] = [
  Alu::Add,
  Alu::Adc,
  Alu::Sub,
  Alu::Sbc,
  Alu::And,
  Alu::Xor,
  Alu::Or,
  Alu::Cp,
];

impl Instruction {
  /// Decode a base opcode together with up to two raw operand bytes as they
  /// appear in memory after it. For the `CB` prefix, `operands[0]` is the
  /// sub-opcode. Exhaustive: every one of the 256 opcodes has an arm.
  pub fn decode(op: u8, operands: [u8; 2]) -> Instruction {
    let n8 = operands[0];
    let n16: u16 = u16::from_le_bytes(operands);

    match op {
      // ---- 0x00-0x0F ----
      0x00 => Instruction::Nop,
      0x01 => Instruction::LdRrN16(Reg16::BC, n16),
      0x02 => Instruction::LdBCA,
      0x03 => Instruction::IncRr(Reg16::BC),
      0x04 => Instruction::IncR8(Reg8::B),
      0x05 => Instruction::DecR8(Reg8::B),
      0x06 => Instruction::LdR8N(Reg8::B, n8),
      0x07 => Instruction::Rlca,
      0x08 => Instruction::LdA16Sp(n16),
      0x09 => Instruction::AddHl(Reg16::BC),
      0x0A => Instruction::LdABC,
      0x0B => Instruction::DecRr(Reg16::BC),
      0x0C => Instruction::IncR8(Reg8::C),
      0x0D => Instruction::DecR8(Reg8::C),
      0x0E => Instruction::LdR8N(Reg8::C, n8),
      0x0F => Instruction::Rrca,

      // ---- 0x10-0x1F ----
      0x10 => Instruction::Stop,
      0x11 => Instruction::LdRrN16(Reg16::DE, n16),
      0x12 => Instruction::LdDEA,
      0x13 => Instruction::IncRr(Reg16::DE),
      0x14 => Instruction::IncR8(Reg8::D),
      0x15 => Instruction::DecR8(Reg8::D),
      0x16 => Instruction::LdR8N(Reg8::D, n8),
      0x17 => Instruction::Rla,
      0x18 => Instruction::Jr(i8::from_ne_bytes([n8])),
      0x19 => Instruction::AddHl(Reg16::DE),
      0x1A => Instruction::LdADE,
      0x1B => Instruction::DecRr(Reg16::DE),
      0x1C => Instruction::IncR8(Reg8::E),
      0x1D => Instruction::DecR8(Reg8::E),
      0x1E => Instruction::LdR8N(Reg8::E, n8),
      0x1F => Instruction::Rra,

      // ---- 0x20-0x2F ----
      0x20 => Instruction::JrCond(Cond::Nz, i8::from_ne_bytes([n8])),
      0x21 => Instruction::LdRrN16(Reg16::HL, n16),
      0x22 => Instruction::LdHlIncA,
      0x23 => Instruction::IncRr(Reg16::HL),
      0x24 => Instruction::IncR8(Reg8::H),
      0x25 => Instruction::DecR8(Reg8::H),
      0x26 => Instruction::LdR8N(Reg8::H, n8),
      0x27 => Instruction::Daa,
      0x28 => Instruction::JrCond(Cond::Z, i8::from_ne_bytes([n8])),
      0x29 => Instruction::AddHl(Reg16::HL),
      0x2A => Instruction::LdAHlInc,
      0x2B => Instruction::DecRr(Reg16::HL),
      0x2C => Instruction::IncR8(Reg8::L),
      0x2D => Instruction::DecR8(Reg8::L),
      0x2E => Instruction::LdR8N(Reg8::L, n8),
      0x2F => Instruction::Cpl,

      // ---- 0x30-0x3F ----
      0x30 => Instruction::JrCond(Cond::Nc, i8::from_ne_bytes([n8])),
      0x31 => Instruction::LdRrN16(Reg16::SP, n16),
      0x32 => Instruction::LdHlDecA,
      0x33 => Instruction::IncRr(Reg16::SP),
      0x34 => Instruction::IncR8(Reg8::HL),
      0x35 => Instruction::DecR8(Reg8::HL),
      0x36 => Instruction::LdR8N(Reg8::HL, n8),
      0x37 => Instruction::Scf,
      0x38 => Instruction::JrCond(Cond::C, i8::from_ne_bytes([n8])),
      0x39 => Instruction::AddHl(Reg16::SP),
      0x3A => Instruction::LdAHlDec,
      0x3B => Instruction::DecRr(Reg16::SP),
      0x3C => Instruction::IncR8(Reg8::A),
      0x3D => Instruction::DecR8(Reg8::A),
      0x3E => Instruction::LdR8N(Reg8::A, n8),
      0x3F => Instruction::Ccf,

      // ---- 0x40-0x7F: LD d,m (0x76 is HALT) ----
      0x76 => Instruction::Halt,
      0x40..=0x7F => {
        let d = REG8[((op >> 3) & 7) as usize];
        let s = REG8[(op & 7) as usize];
        Instruction::LdR8R8(d, s)
      }

      // ---- 0x80-0xBF: ALU A, r (op in bits 5-3, register in bits 2-0) ----
      0x80..=0xBF => {
        let a = ALU[((op >> 3) & 7) as usize];
        let s = REG8[(op & 7) as usize];
        Instruction::AluR8(a, s)
      }

      // ---- 0xC0-0xFF ----
      0xC0 => Instruction::RetCond(Cond::Nz),
      0xC1 => Instruction::Pop(Reg16::BC),
      0xC2 => Instruction::JpCond(Cond::Nz, n16),
      0xC3 => Instruction::Jp(n16),
      0xC4 => Instruction::CallCond(Cond::Nz, n16),
      0xC5 => Instruction::Push(Reg16::BC),
      0xC6 => Instruction::AluN(Alu::Add, n8),
      0xC7 => Instruction::Rst(0x00),
      0xC8 => Instruction::RetCond(Cond::Z),
      0xC9 => Instruction::Ret,
      0xCA => Instruction::JpCond(Cond::Z, n16),
      0xCB => {
        let sub = n8;
        let r = REG8[(sub & 7) as usize];
        let cb = if sub < 0x40 {
          // Rotates/shifts: function in bits 5-3.
          match (sub >> 3) & 7 {
            0 => CbOp::Rlc,
            1 => CbOp::Rrc,
            2 => CbOp::Rl,
            3 => CbOp::Rr,
            4 => CbOp::Sla,
            5 => CbOp::Sra,
            6 => CbOp::Swap,
            _ => CbOp::Srl,
          }
        } else if sub < 0x80 {
          // BIT b, r: bit index in bits 5-3.
          CbOp::Bit((sub >> 3) & 7)
        } else if sub < 0xC0 {
          // RES b, r: bit index in bits 5-3.
          CbOp::Res((sub >> 3) & 7)
        } else {
          // SET b, r: bit index in bits 5-3.
          CbOp::Set((sub >> 3) & 7)
        };
        Instruction::Cb(cb, r)
      }
      0xCC => Instruction::CallCond(Cond::Z, n16),
      0xCD => Instruction::Call(n16),
      0xCE => Instruction::AluN(Alu::Adc, n8),
      0xCF => Instruction::Rst(0x08),
      0xD0 => Instruction::RetCond(Cond::Nc),
      0xD1 => Instruction::Pop(Reg16::DE),
      0xD2 => Instruction::JpCond(Cond::Nc, n16),
      0xD4 => Instruction::CallCond(Cond::Nc, n16),
      0xD5 => Instruction::Push(Reg16::DE),
      0xD6 => Instruction::AluN(Alu::Sub, n8),
      0xD7 => Instruction::Rst(0x10),
      0xD8 => Instruction::RetCond(Cond::C),
      0xD9 => Instruction::Reti,
      0xDA => Instruction::JpCond(Cond::C, n16),
      0xDC => Instruction::CallCond(Cond::C, n16),
      0xDE => Instruction::AluN(Alu::Sbc, n8),
      0xDF => Instruction::Rst(0x18),
      0xE0 => Instruction::LdhStore(n8),
      0xE1 => Instruction::Pop(Reg16::HL),
      0xE2 => Instruction::LdhCStore,
      0xE5 => Instruction::Push(Reg16::HL),
      0xE6 => Instruction::AluN(Alu::And, n8),
      0xE7 => Instruction::Rst(0x20),
      0xE8 => Instruction::AddSp(i8::from_ne_bytes([n8])),
      0xE9 => Instruction::JpHl,
      0xEA => Instruction::LdA16R(n16),
      0xEE => Instruction::AluN(Alu::Xor, n8),
      0xEF => Instruction::Rst(0x28),
      0xF0 => Instruction::LdhLoad(n8),
      0xF1 => Instruction::Pop(Reg16::AF),
      0xF2 => Instruction::LdhCLoad,
      0xF3 => Instruction::Di,
      0xF5 => Instruction::Push(Reg16::AF),
      0xF6 => Instruction::AluN(Alu::Or, n8),
      0xF7 => Instruction::Rst(0x30),
      0xF8 => Instruction::LdHlSpR8(i8::from_ne_bytes([n8])),
      0xF9 => Instruction::LdSpHl,
      0xFA => Instruction::LdRA16(n16),
      0xFB => Instruction::Ei,
      0xFE => Instruction::AluN(Alu::Cp, n8),
      0xFF => Instruction::Rst(0x38),

      // The eleven opcodes undefined on the Game Boy.
      0xD3 | 0xDB | 0xDD | 0xE3 | 0xE4 | 0xEB | 0xEC | 0xED | 0xF4 | 0xFC
      | 0xFD => Instruction::Undefined(op),
    }
  }

  /// Total instruction length in bytes (opcode + operands).
  /// Pure decode-table lookup, so it is usable in const contexts.
  pub const fn size(&self) -> u8 {
    match self {
      Instruction::LdRrN16(..)
      | Instruction::LdA16Sp(..)
      | Instruction::LdA16R(..)
      | Instruction::LdRA16(..)
      | Instruction::Jp(..)
      | Instruction::JpCond(..)
      | Instruction::Call(..)
      | Instruction::CallCond(..) => 3,
      Instruction::LdR8N(..)
      | Instruction::AluN(..)
      | Instruction::Jr(..)
      | Instruction::JrCond(..)
      | Instruction::LdhStore(..)
      | Instruction::LdhLoad(..)
      | Instruction::AddSp(..)
      | Instruction::LdHlSpR8(..)
      | Instruction::Cb(..) => 2,
      _ => 1,
    }
  }
}

// ---- Display: canonical mnemonics ----

impl fmt::Display for Reg8 {
  fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
    let s = match self {
      Reg8::B => "B",
      Reg8::C => "C",
      Reg8::D => "D",
      Reg8::E => "E",
      Reg8::H => "H",
      Reg8::L => "L",
      Reg8::A => "A",
      Reg8::HL => "(HL)",
    };
    f.write_str(s)
  }
}

impl fmt::Display for Reg16 {
  fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
    let s = match self {
      Reg16::BC => "BC",
      Reg16::DE => "DE",
      Reg16::HL => "HL",
      Reg16::SP => "SP",
      Reg16::AF => "AF",
    };
    f.write_str(s)
  }
}

impl fmt::Display for Alu {
  fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
    let s = match self {
      Alu::Add => "ADD",
      Alu::Adc => "ADC",
      Alu::Sub => "SUB",
      Alu::Sbc => "SBC",
      Alu::And => "AND",
      Alu::Xor => "XOR",
      Alu::Or => "OR",
      Alu::Cp => "CP",
    };
    f.write_str(s)
  }
}

impl fmt::Display for Cond {
  fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
    let s = match self {
      Cond::Nz => "NZ",
      Cond::Z => "Z",
      Cond::Nc => "NC",
      Cond::C => "C",
    };
    f.write_str(s)
  }
}

impl fmt::Display for CbOp {
  fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
    match self {
      CbOp::Rlc => f.write_str("RLC"),
      CbOp::Rrc => f.write_str("RRC"),
      CbOp::Rl => f.write_str("RL"),
      CbOp::Rr => f.write_str("RR"),
      CbOp::Sla => f.write_str("SLA"),
      CbOp::Sra => f.write_str("SRA"),
      CbOp::Swap => f.write_str("SWAP"),
      CbOp::Srl => f.write_str("SRL"),
      CbOp::Set(b) => write!(f, "SET {b}"),
      CbOp::Bit(b) => write!(f, "BIT {b}"),
      CbOp::Res(b) => write!(f, "RES {b}"),
    }
  }
}

impl fmt::Display for Instruction {
  fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
    match self {
      Instruction::Nop => f.write_str("NOP"),
      Instruction::Undefined(code) => write!(f, "UNDEF 0x{code:02x}"),
      Instruction::Halt => f.write_str("HALT"),
      Instruction::Stop => f.write_str("STOP"),
      Instruction::Reti => f.write_str("RETI"),
      Instruction::Di => f.write_str("DI"),
      Instruction::Ei => f.write_str("EI"),
      Instruction::Daa => f.write_str("DAA"),
      Instruction::Cpl => f.write_str("CPL"),
      Instruction::Scf => f.write_str("SCF"),
      Instruction::Ccf => f.write_str("CCF"),

      Instruction::LdRrN16(rr, v) => write!(f, "LD {rr},{v:#06x}"),
      Instruction::LdR8N(r, v) => write!(f, "LD {r},{v:#04x}"),
      Instruction::LdR8R8(d, s) => write!(f, "LD {d},{s}"),
      Instruction::LdA16Sp(v) => write!(f, "LD ({v:#06x}),SP"),
      Instruction::LdRA16(v) => write!(f, "LD A,({v:#06x})"),
      Instruction::LdA16R(v) => write!(f, "LD ({v:#06x}),A"),
      Instruction::LdBCA => f.write_str("LD (BC),A"),
      Instruction::LdDEA => f.write_str("LD (DE),A"),
      Instruction::LdABC => f.write_str("LD A,(BC)"),
      Instruction::LdADE => f.write_str("LD A,(DE)"),
      Instruction::LdHlIncA => f.write_str("LD (HL+),A"),
      Instruction::LdAHlInc => f.write_str("LD A,(HL+)"),
      Instruction::LdHlDecA => f.write_str("LD (HL-),A"),
      Instruction::LdAHlDec => f.write_str("LD A,(HL-)"),
      Instruction::LdhStore(n) => {
        write!(f, "LD ({:04x}),A", 0xFF00u16 + u16::from(*n))
      }
      Instruction::LdhLoad(n) => {
        write!(f, "LD A,({:04x})", 0xFF00u16 + u16::from(*n))
      }
      Instruction::LdhCStore => f.write_str("LD (C),A"),
      Instruction::LdhCLoad => f.write_str("LD A,(C)"),

      Instruction::AluR8(a, r) => write!(f, "{a} A,{r}"),
      Instruction::AluN(a, v) => write!(f, "{a} A,{v:#04x}"),

      Instruction::Rlca => f.write_str("RLCA"),
      Instruction::Rrca => f.write_str("RRCA"),
      Instruction::Rla => f.write_str("RLA"),
      Instruction::Rra => f.write_str("RRA"),

      Instruction::Jp(v) => write!(f, "JP {v:#06x}"),
      Instruction::JpCond(c, v) => write!(f, "JP {c},{v:#06x}"),
      Instruction::JpHl => f.write_str("JP (HL)"),
      Instruction::Call(v) => write!(f, "CALL {v:#06x}"),
      Instruction::CallCond(c, v) => write!(f, "CALL {c},{v:#06x}"),
      Instruction::Ret => f.write_str("RET"),
      Instruction::RetCond(c) => write!(f, "RET {c}"),
      Instruction::Rst(v) => write!(f, "RST {v:#04x}"),
      Instruction::Jr(n) => write!(f, "JR {n:+}"),
      Instruction::JrCond(c, n) => write!(f, "JR {c},{n:+}"),

      Instruction::Push(rr) => write!(f, "PUSH {rr}"),
      Instruction::Pop(rr) => write!(f, "POP {rr}"),
      Instruction::AddHl(rr) => write!(f, "ADD HL,{rr}"),
      Instruction::IncRr(rr) => write!(f, "INC {rr}"),
      Instruction::DecRr(rr) => write!(f, "DEC {rr}"),
      Instruction::LdSpHl => f.write_str("LD SP,HL"),
      Instruction::LdHlSpR8(n) => write!(f, "LD HL,SP{n:+}"),
      Instruction::AddSp(n) => write!(f, "ADD SP,{n:+}"),

      Instruction::IncR8(r) => write!(f, "INC {r}"),
      Instruction::DecR8(r) => write!(f, "DEC {r}"),

      Instruction::Cb(cb, r) => match cb {
        // SET/BIT/RES take the operand directly after a comma.
        CbOp::Set(b) => write!(f, "SET {b},{r}"),
        CbOp::Bit(b) => write!(f, "BIT {b},{r}"),
        CbOp::Res(b) => write!(f, "RES {b},{r}"),
        _ => write!(f, "{cb} {r}"),
      },
    }
  }
}

/// Owned byte encoding of one instruction (1-3 bytes).
///
/// Iterates without allocating, so programs assemble with
/// `program.iter().flat_map(Instruction::encoding)`.
#[cfg(test)]
#[derive(Clone, Debug)]
pub struct Encoding {
  bytes: [u8; 3],
  len: u8,
  pos: u8,
}

#[cfg(test)]
impl From<[u8; 1]> for Encoding {
  fn from(bytes: [u8; 1]) -> Self {
    Self {
      bytes: [bytes[0], 0, 0],
      len: 1,
      pos: 0,
    }
  }
}

#[cfg(test)]
impl From<[u8; 2]> for Encoding {
  fn from(bytes: [u8; 2]) -> Self {
    Self {
      bytes: [bytes[0], bytes[1], 0],
      len: 2,
      pos: 0,
    }
  }
}

#[cfg(test)]
impl From<[u8; 3]> for Encoding {
  fn from(bytes: [u8; 3]) -> Self {
    Self {
      bytes,
      len: 3,
      pos: 0,
    }
  }
}

#[cfg(test)]
impl Iterator for Encoding {
  type Item = u8;

  fn next(&mut self) -> Option<u8> {
    if self.pos < self.len {
      let byte = self.bytes[self.pos as usize];
      self.pos += 1;
      Some(byte)
    } else {
      None
    }
  }

  fn size_hint(&self) -> (usize, Option<usize>) {
    let remaining = (self.len - self.pos) as usize;
    (remaining, Some(remaining))
  }
}

/// 3-bit register code shared by most families.
/// Register index in opcode bit fields. Pure table, const-usable.
#[cfg(test)]
const fn reg_code(r: Reg8) -> u8 {
  match r {
    Reg8::B => 0,
    Reg8::C => 1,
    Reg8::D => 2,
    Reg8::E => 3,
    Reg8::H => 4,
    Reg8::L => 5,
    Reg8::HL => 6,
    Reg8::A => 7,
  }
}

/// 3-bit ALU operation code.
#[cfg(test)]
const fn alu_code(a: Alu) -> u8 {
  match a {
    Alu::Add => 0,
    Alu::Adc => 1,
    Alu::Sub => 2,
    Alu::Sbc => 3,
    Alu::And => 4,
    Alu::Xor => 5,
    Alu::Or => 6,
    Alu::Cp => 7,
  }
}

/// 2-bit condition code.
#[cfg(test)]
const fn cond_code(c: Cond) -> u8 {
  match c {
    Cond::Nz => 0,
    Cond::Z => 1,
    Cond::Nc => 2,
    Cond::C => 3,
  }
}

/// 2-bit code for the LD/ADD/INC/DEC 16-bit families (no AF slot).
#[cfg(test)]
fn rr16_code(rr: Reg16) -> u8 {
  match rr {
    Reg16::BC => 0,
    Reg16::DE => 1,
    Reg16::HL => 2,
    Reg16::SP => 3,
    Reg16::AF => unreachable!("no hardware encoding"),
  }
}

/// 2-bit code for PUSH/POP (no SP slot).
#[cfg(test)]
fn stk_code(rr: Reg16) -> u8 {
  match rr {
    Reg16::BC => 0,
    Reg16::DE => 1,
    Reg16::HL => 2,
    Reg16::AF => 3,
    Reg16::SP => unreachable!("no hardware encoding"),
  }
}

#[cfg(test)]
impl Instruction {
  /// Byte encoding, mirroring the `Display` arms one for one. Register
  /// combinations with no hardware encoding (e.g. `Push(SP)`,
  /// `LdR8R8(Hl, Hl)`) cannot be produced by `decode` and panic here.
  pub fn encoding(&self) -> Encoding {
    match self {
      Instruction::Nop => [0x00].into(),
      Instruction::Halt => [0x76].into(),
      Instruction::Stop => [0x10].into(),
      Instruction::Reti => [0xD9].into(),
      Instruction::Di => [0xF3].into(),
      Instruction::Ei => [0xFB].into(),
      Instruction::Daa => [0x27].into(),
      Instruction::Cpl => [0x2F].into(),
      Instruction::Scf => [0x37].into(),
      Instruction::Ccf => [0x3F].into(),
      Instruction::Undefined(code) => [*code].into(),

      Instruction::LdRrN16(rr, v) => {
        let [lo, hi] = v.to_le_bytes();
        let base = match rr {
          Reg16::BC => 0x01,
          Reg16::DE => 0x11,
          Reg16::HL => 0x21,
          Reg16::SP => 0x31,
          Reg16::AF => unreachable!("no hardware encoding"),
        };
        [base, lo, hi].into()
      }
      Instruction::LdR8N(r, v) => [0x06 | reg_code(*r) << 3, *v].into(),
      Instruction::LdR8R8(d, s) => {
        if matches!(d, Reg8::HL) && matches!(s, Reg8::HL) {
          unreachable!("no hardware encoding");
        }
        [0x40 | reg_code(*d) << 3 | reg_code(*s)].into()
      }
      Instruction::LdA16Sp(v) => {
        let [lo, hi] = v.to_le_bytes();
        [0x08, lo, hi].into()
      }
      Instruction::LdRA16(v) => {
        let [lo, hi] = v.to_le_bytes();
        [0xFA, lo, hi].into()
      }
      Instruction::LdA16R(v) => {
        let [lo, hi] = v.to_le_bytes();
        [0xEA, lo, hi].into()
      }
      Instruction::LdBCA => [0x02].into(),
      Instruction::LdDEA => [0x12].into(),
      Instruction::LdABC => [0x0A].into(),
      Instruction::LdADE => [0x1A].into(),
      Instruction::LdHlIncA => [0x22].into(),
      Instruction::LdAHlInc => [0x2A].into(),
      Instruction::LdHlDecA => [0x32].into(),
      Instruction::LdAHlDec => [0x3A].into(),
      Instruction::LdhStore(n) => [0xE0, *n].into(),
      Instruction::LdhLoad(n) => [0xF0, *n].into(),
      Instruction::LdhCStore => [0xE2].into(),
      Instruction::LdhCLoad => [0xF2].into(),

      Instruction::AluR8(a, r) => {
        [0x80 | alu_code(*a) << 3 | reg_code(*r)].into()
      }
      Instruction::AluN(a, v) => [0xC6 | alu_code(*a) << 3, *v].into(),

      Instruction::Rlca => [0x07].into(),
      Instruction::Rrca => [0x0F].into(),
      Instruction::Rla => [0x17].into(),
      Instruction::Rra => [0x1F].into(),

      Instruction::Jp(v) => {
        let [lo, hi] = v.to_le_bytes();
        [0xC3, lo, hi].into()
      }
      Instruction::JpCond(c, v) => {
        let [lo, hi] = v.to_le_bytes();
        [0xC2 | cond_code(*c) << 3, lo, hi].into()
      }
      Instruction::JpHl => [0xE9].into(),
      Instruction::Call(v) => {
        let [lo, hi] = v.to_le_bytes();
        [0xCD, lo, hi].into()
      }
      Instruction::CallCond(c, v) => {
        let [lo, hi] = v.to_le_bytes();
        [0xC4 | cond_code(*c) << 3, lo, hi].into()
      }
      Instruction::Ret => [0xC9].into(),
      Instruction::RetCond(c) => [0xC0 | cond_code(*c) << 3].into(),
      Instruction::Rst(v) => [0xC7 | v].into(),
      Instruction::Jr(n) => [0x18, n.to_le_bytes()[0]].into(),
      Instruction::JrCond(c, n) => {
        [0x20 | cond_code(*c) << 3, n.to_le_bytes()[0]].into()
      }

      Instruction::Push(rr) => [0xC5 | stk_code(*rr) << 4].into(),
      Instruction::Pop(rr) => [0xC1 | stk_code(*rr) << 4].into(),
      Instruction::AddHl(rr) => [0x09 | rr16_code(*rr) << 4].into(),
      Instruction::IncRr(rr) => [0x03 | rr16_code(*rr) << 4].into(),
      Instruction::DecRr(rr) => [0x0B | rr16_code(*rr) << 4].into(),
      Instruction::LdSpHl => [0xF9].into(),
      Instruction::LdHlSpR8(n) => [0xF8, n.to_le_bytes()[0]].into(),
      Instruction::AddSp(n) => [0xE8, n.to_le_bytes()[0]].into(),

      Instruction::IncR8(r) => [0x04 | reg_code(*r) << 3].into(),
      Instruction::DecR8(r) => [0x05 | reg_code(*r) << 3].into(),

      Instruction::Cb(cb, r) => {
        let rc = reg_code(*r);
        let sub = match cb {
          CbOp::Bit(b) => 0x40 | (b << 3) | rc,
          CbOp::Res(b) => 0x80 | (b << 3) | rc,
          CbOp::Set(b) => 0xC0 | (b << 3) | rc,
          CbOp::Rlc => rc,
          CbOp::Rrc => 0x08 | rc,
          CbOp::Rl => 0x10 | rc,
          CbOp::Rr => 0x18 | rc,
          CbOp::Sla => 0x20 | rc,
          CbOp::Sra => 0x28 | rc,
          CbOp::Swap => 0x30 | rc,
          CbOp::Srl => 0x38 | rc,
        };
        [0xCB, sub].into()
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn text(op: u8, operands: &[u8]) -> String {
    let mut ops = [0u8; 2];
    for (i, b) in operands.iter().take(2).enumerate() {
      ops[i] = *b;
    }
    format!("{}", Instruction::decode(op, ops))
  }

  #[test]
  fn canonical_names() {
    assert_eq!(text(0x00, &[]), "NOP");
    assert_eq!(text(0xE5, &[]), "PUSH HL");
    assert_eq!(text(0xC9, &[]), "RET");
    assert_eq!(text(0xC3, &[0x37, 0x06]), "JP 0x0637");
    assert_eq!(text(0x21, &[0x8f, 0x0b]), "LD HL,0x0b8f");
    assert_eq!(text(0x18, &[0x05]), "JR +5");
    assert_eq!(text(0xCB, &[0x37]), "SWAP A");
    assert_eq!(text(0xCB, &[0x3F]), "SRL A");
    assert_eq!(text(0xCB, &[0x07]), "RLC A");
    assert_eq!(text(0xCB, &[0x1E]), "RR (HL)");
    assert_eq!(text(0xCB, &[0x40]), "BIT 0,B");
    assert_eq!(text(0xCB, &[0x47]), "BIT 0,A");
    assert_eq!(text(0xCB, &[0xC6]), "SET 0,(HL)");
    assert_eq!(text(0xCB, &[0xD6]), "SET 2,(HL)");
    assert_eq!(text(0xCB, &[0x86]), "RES 0,(HL)");
    assert_eq!(text(0x47, &[]), "LD B,A");
    assert_eq!(text(0x86, &[]), "ADD A,(HL)");
  }

  #[test]
  fn gameboy_not_z80() {
    // These opcodes differ from the Z80 mapping; pin the Game Boy (LR35902)
    // behavior. The full 512-opcode table is pinned in
    // tests/opcode_reference.rs against tools/opcodes.json.
    assert_eq!(text(0x02, &[]), "LD (BC),A");
    assert_eq!(text(0x12, &[]), "LD (DE),A");
    assert_eq!(text(0x22, &[]), "LD (HL+),A");
    assert_eq!(text(0x32, &[]), "LD (HL-),A");
    assert_eq!(text(0x07, &[]), "RLCA");
    assert_eq!(text(0x0F, &[]), "RRCA");
    assert_eq!(text(0x17, &[]), "RLA");
    assert_eq!(text(0x1F, &[]), "RRA");
    assert_eq!(text(0x0A, &[]), "LD A,(BC)");
    assert_eq!(text(0x1A, &[]), "LD A,(DE)");
    assert_eq!(text(0x2A, &[]), "LD A,(HL+)");
    assert_eq!(text(0x3A, &[]), "LD A,(HL-)");
    assert_eq!(text(0xF8, &[0xFB]), "LD HL,SP-5");
    assert_eq!(text(0xF9, &[]), "LD SP,HL");
    // CB 0x30-0x37 is SWAP; CB 0x38-0x3F is SRL (SLL does not exist).
    assert_eq!(text(0xCB, &[0x30]), "SWAP B");
    assert_eq!(text(0xCB, &[0x38]), "SRL B");
    // ALU A,r: 0xA8 is XOR, 0xB0 is OR.
    assert_eq!(text(0xA8, &[]), "XOR A,B");
    assert_eq!(text(0xB0, &[]), "OR A,B");
    assert_eq!(text(0x98, &[]), "SBC A,B");
    // Undefined opcodes decode distinctly from NOP.
    assert_eq!(text(0xD3, &[]), "UNDEF 0xd3");
    assert_eq!(text(0xED, &[]), "UNDEF 0xed");
  }

  #[test]
  fn sizes() {
    // Evaluated at compile time: size() is const.
    const NOP_LEN: u8 = Instruction::Nop.size();
    const JP_LEN: u8 = Instruction::Jp(0x1234).size();
    assert_eq!(NOP_LEN, 1);
    assert_eq!(JP_LEN, 3);
    assert_eq!(Instruction::decode(0x3E, [1, 0]).size(), 2);
    assert_eq!(Instruction::decode(0xC3, [0, 0]).size(), 3);
    // STOP is 1 byte per the opcode reference (the two trailing bytes on
    // real hardware are not counted).
    assert_eq!(Instruction::decode(0x10, [0, 0]).size(), 1);
    assert_eq!(Instruction::decode(0xCB, [0, 0]).size(), 2);
    assert_eq!(Instruction::decode(0xE8, [1, 0]).size(), 2);
    assert_eq!(Instruction::decode(0xF8, [1, 0]).size(), 2);
    assert_eq!(Instruction::decode(0x2A, [0, 0]).size(), 1);
  }

  /// Fetch-length probe contract: decoded size must not depend on
  /// operand values, so the fetch stage may probe length with dummy
  /// bytes and read exactly the operands the instruction needs.
  /// Exhaustive over all 256 base opcodes and all 256 CB sub-opcodes.
  #[test]
  fn size_independent_of_operands() {
    for op in 0..=255u8 {
      let expected = Instruction::decode(op, [0x00, 0x00]).size();
      for operands in [[0xFF, 0xFF], [0x12, 0x34], [0x80, 0x01]] {
        assert_eq!(
          Instruction::decode(op, operands).size(),
          expected,
          "size of op {op:#04X} varies with operands"
        );
      }
      if op == 0xCB {
        for sub in 0..=255u8 {
          assert_eq!(
            Instruction::decode(0xCB, [sub, 0x00]).size(),
            2,
            "CB sub {sub:#04X} must be 2 bytes"
          );
        }
      }
    }
  }
}

/// One decoded instruction as a debugger shows it: its text and length.
pub struct Disassembly {
  text: String,
  size: u8,
}

impl Disassembly {
  /// The mnemonic and operands, e.g. `LD A,$12`.
  #[must_use]
  pub fn text(&self) -> &str {
    &self.text
  }

  /// Bytes the instruction occupies, opcode included.
  #[must_use]
  pub fn size(&self) -> u8 {
    self.size
  }
}

/// Decode the instruction at the start of `bytes`: the opcode followed by up
/// to two operand bytes. Bytes past the instruction's length are ignored.
#[must_use]
pub fn disassemble(bytes: [u8; 3]) -> Disassembly {
  let instr = Instruction::decode(bytes[0], [bytes[1], bytes[2]]);
  Disassembly {
    text: instr.to_string(),
    size: instr.size(),
  }
}
