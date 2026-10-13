//! Micro-op tables (micro-op plan, phase 1).
//!
//! Each opcode is a static sequence of micro-ops, one per M-cycle. The
//! table is the bus-access shape of the instruction: where each read and
//! write falls, and what it carries. The CPU does not read these yet; the
//! phase 2 executor will. `micro_expected.txt` holds the trace each entry
//! must produce, and the gate test below checks the two agree.
//!
//! Cost rule: a micro-op that is not zero-cost takes one M-cycle. Zero-cost
//! ops (`SetPc`, `CondSkip`, `SampleIrq`, `StopEffect`, `Commit`) sit in the
//! M-cycle of the op before them.
//!
//! Sources: each BASE body was written from gbctr and checked against SameBoy
//! (`sm83_cpu.c`), with identical results. CB bodies follow the CB rule (the
//! register forms have no bus access; the (HL) forms read, and write except
//! for BIT). Every entry's M-cycle count matches the legacy CPU on both
//! branch outcomes, except STOP (two M-cycles here, one in the legacy CPU
//! until phase 4).

#![allow(dead_code)] // Unused until the phase 2 executor reads the tables.

use crate::instr::Reg8;

/// Temporary byte. `T0` holds the first operand, `T1` the second.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tmp {
  T0,
  T1,
}

/// Address of a read or write. Relative addresses are resolved at run time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Addr {
  Bc,
  De,
  Hl,
  /// HL, then HL is incremented.
  HlInc,
  /// HL, then HL is decremented.
  HlDec,
  /// PC, read without advancing it (the interrupt dispatch reads it).
  Pc,
  /// T1T0: the 16-bit address the instruction read as operands.
  Temp16,
  /// T1T0 + 1.
  Temp16Plus1,
  /// $FF00 + T0.
  HighTemp,
  /// $FF00 + C.
  HighC,
}

/// Byte a write (or a push) carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Src8 {
  Reg(Reg8),
  F,
  Temp(Tmp),
  /// The result of the instruction's ALU step.
  Alu,
  PcHi,
  PcLo,
  SpHi,
  SpLo,
}

/// Where a control transfer sets PC from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PcSrc {
  /// T1T0 (JP nn, CALL, RET).
  Abs,
  /// PC + the signed byte in T0 (JR).
  Rel(Tmp),
  /// HL (JP HL).
  HlPtr,
  /// A fixed vector (RST).
  Vector(u8),
}

/// Condition a `CondSkip` tests. The op after it runs when the gate holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Gate {
  Nz,
  Z,
  Nc,
  C,
  /// No interrupt pending (IE & IF has no bit set). STOP's padding read.
  IrqClear,
}

/// One micro-op. Costs are fixed per variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MicroOp {
  /// Read PC at the start of an instruction, and advance PC. One M-cycle.
  FetchOpcode,
  /// The second opcode byte of a CB-prefixed instruction. One M-cycle.
  FetchCb,
  /// Read PC into a temporary, and advance PC. One M-cycle.
  ReadImm8(Tmp),
  /// Read an address into a temporary. One M-cycle.
  Read8(Addr, Tmp),
  /// Write a byte to an address. One M-cycle.
  Write8(Addr, Src8),
  /// Decrement SP and write the byte at the new SP. One M-cycle.
  PushHi(Src8),
  /// Decrement SP and write the byte at the new SP. One M-cycle.
  PushLo(Src8),
  /// Read SP into a temporary, then increment SP. One M-cycle.
  PopLo(Tmp),
  /// Read SP into a temporary, then increment SP. One M-cycle.
  PopHi(Tmp),
  /// Idle M-cycle with no bus access. One M-cycle.
  Internal,
  /// If the gate does not hold, skip the next `skip` micro-ops. Zero cost.
  CondSkip { gate: Gate, skip: u8 },
  /// Set PC. Zero cost.
  SetPc(PcSrc),
  /// Read IE and IF without a bus access. Zero cost.
  SampleIrq,
  /// The speed switch and DIV reset that STOP performs. Zero cost.
  StopEffect,
  /// Set PC to the vector of the highest-priority requested interrupt, clear its
  /// IF bit, and clear IME and HALT; with nothing requested, PC becomes 0.
  Dispatch,
  /// The instruction's ALU and flag step. Zero cost; no bus access.
  Commit,
}

use MicroOp::*;

/// Base opcodes. Each table starts at M1, with the opcode fetch.
/// Interrupt dispatch (micro-op plan, Interrupts): five M-cycles. The high push
/// is followed by a re-sample of IE, and the low push by an AND with IF.
pub(crate) static DISPATCH: &[MicroOp] = &[
  Read8(Addr::Pc, Tmp::T0),
  Internal,
  Internal,
  PushHi(Src8::PcHi),
  SampleIrq,
  PushLo(Src8::PcLo),
  Dispatch,
];

/// A halt wake: one idle M-cycle, after which the CPU dispatches (IME set) or
/// fetches (IME clear). Mooneye halt_ime1_timing2 and halt_ime0_nointr_timing.
pub(crate) static WAKE: &[MicroOp] = &[Internal];

pub(crate) static BASE: [&[MicroOp]; 256] = [
  // 0x00 NOP
  &[FetchOpcode, Commit],
  // 0x01 LD BC,nn
  &[FetchOpcode, ReadImm8(Tmp::T0), ReadImm8(Tmp::T1), Commit],
  // 0x02 LD (BC),A
  &[FetchOpcode, Write8(Addr::Bc, Src8::Reg(Reg8::A)), Commit],
  // 0x03 INC BC
  &[FetchOpcode, Internal, Commit],
  // 0x04 INC B
  &[FetchOpcode, Commit],
  // 0x05 DEC B
  &[FetchOpcode, Commit],
  // 0x06 LD B,n
  &[FetchOpcode, ReadImm8(Tmp::T0), Commit],
  // 0x07 RLCA
  &[FetchOpcode, Commit],
  // 0x08 LD (a16),SP
  &[
    FetchOpcode,
    ReadImm8(Tmp::T0),
    ReadImm8(Tmp::T1),
    Write8(Addr::Temp16, Src8::SpLo),
    Write8(Addr::Temp16Plus1, Src8::SpHi),
    Commit,
  ],
  // 0x09 ADD HL,BC
  &[FetchOpcode, Internal, Commit],
  // 0x0A LD A,(BC)
  &[FetchOpcode, Read8(Addr::Bc, Tmp::T0), Commit],
  // 0x0B DEC BC
  &[FetchOpcode, Internal, Commit],
  // 0x0C INC C
  &[FetchOpcode, Commit],
  // 0x0D DEC C
  &[FetchOpcode, Commit],
  // 0x0E LD C,n
  &[FetchOpcode, ReadImm8(Tmp::T0), Commit],
  // 0x0F RRCA
  &[FetchOpcode, Commit],
  // 0x10 STOP
  &[
    FetchOpcode,
    SampleIrq,
    CondSkip {
      gate: Gate::IrqClear,
      skip: 1,
    },
    ReadImm8(Tmp::T0),
    StopEffect,
    Commit,
  ],
  // 0x11 LD DE,nn
  &[FetchOpcode, ReadImm8(Tmp::T0), ReadImm8(Tmp::T1), Commit],
  // 0x12 LD (DE),A
  &[FetchOpcode, Write8(Addr::De, Src8::Reg(Reg8::A)), Commit],
  // 0x13 INC DE
  &[FetchOpcode, Internal, Commit],
  // 0x14 INC D
  &[FetchOpcode, Commit],
  // 0x15 DEC D
  &[FetchOpcode, Commit],
  // 0x16 LD D,n
  &[FetchOpcode, ReadImm8(Tmp::T0), Commit],
  // 0x17 RLA
  &[FetchOpcode, Commit],
  // 0x18 JR e
  &[
    FetchOpcode,
    ReadImm8(Tmp::T0),
    Internal,
    SetPc(PcSrc::Rel(Tmp::T0)),
    Commit,
  ],
  // 0x19 ADD HL,DE
  &[FetchOpcode, Internal, Commit],
  // 0x1A LD A,(DE)
  &[FetchOpcode, Read8(Addr::De, Tmp::T0), Commit],
  // 0x1B DEC DE
  &[FetchOpcode, Internal, Commit],
  // 0x1C INC E
  &[FetchOpcode, Commit],
  // 0x1D DEC E
  &[FetchOpcode, Commit],
  // 0x1E LD E,n
  &[FetchOpcode, ReadImm8(Tmp::T0), Commit],
  // 0x1F RRA
  &[FetchOpcode, Commit],
  // 0x20 JR NZ,e
  &[
    FetchOpcode,
    ReadImm8(Tmp::T0),
    CondSkip {
      gate: Gate::Nz,
      skip: 2,
    },
    Internal,
    SetPc(PcSrc::Rel(Tmp::T0)),
    Commit,
  ],
  // 0x21 LD HL,nn
  &[FetchOpcode, ReadImm8(Tmp::T0), ReadImm8(Tmp::T1), Commit],
  // 0x22 LD (HL+),A
  &[FetchOpcode, Write8(Addr::HlInc, Src8::Reg(Reg8::A)), Commit],
  // 0x23 INC HL
  &[FetchOpcode, Internal, Commit],
  // 0x24 INC H
  &[FetchOpcode, Commit],
  // 0x25 DEC H
  &[FetchOpcode, Commit],
  // 0x26 LD H,n
  &[FetchOpcode, ReadImm8(Tmp::T0), Commit],
  // 0x27 DAA
  &[FetchOpcode, Commit],
  // 0x28 JR Z,e
  &[
    FetchOpcode,
    ReadImm8(Tmp::T0),
    CondSkip {
      gate: Gate::Z,
      skip: 2,
    },
    Internal,
    SetPc(PcSrc::Rel(Tmp::T0)),
    Commit,
  ],
  // 0x29 ADD HL,HL
  &[FetchOpcode, Internal, Commit],
  // 0x2A LD A,(HL+)
  &[FetchOpcode, Read8(Addr::HlInc, Tmp::T0), Commit],
  // 0x2B DEC HL
  &[FetchOpcode, Internal, Commit],
  // 0x2C INC L
  &[FetchOpcode, Commit],
  // 0x2D DEC L
  &[FetchOpcode, Commit],
  // 0x2E LD L,n
  &[FetchOpcode, ReadImm8(Tmp::T0), Commit],
  // 0x2F CPL
  &[FetchOpcode, Commit],
  // 0x30 JR NC,e
  &[
    FetchOpcode,
    ReadImm8(Tmp::T0),
    CondSkip {
      gate: Gate::Nc,
      skip: 2,
    },
    Internal,
    SetPc(PcSrc::Rel(Tmp::T0)),
    Commit,
  ],
  // 0x31 LD SP,nn
  &[FetchOpcode, ReadImm8(Tmp::T0), ReadImm8(Tmp::T1), Commit],
  // 0x32 LD (HL-),A
  &[FetchOpcode, Write8(Addr::HlDec, Src8::Reg(Reg8::A)), Commit],
  // 0x33 INC SP
  &[FetchOpcode, Internal, Commit],
  // 0x34 INC (HL)
  &[
    FetchOpcode,
    Read8(Addr::Hl, Tmp::T0),
    Write8(Addr::Hl, Src8::Alu),
    Commit,
  ],
  // 0x35 DEC (HL)
  &[
    FetchOpcode,
    Read8(Addr::Hl, Tmp::T0),
    Write8(Addr::Hl, Src8::Alu),
    Commit,
  ],
  // 0x36 LD (HL),n
  &[
    FetchOpcode,
    ReadImm8(Tmp::T0),
    Write8(Addr::Hl, Src8::Temp(Tmp::T0)),
    Commit,
  ],
  // 0x37 SCF
  &[FetchOpcode, Commit],
  // 0x38 JR C,e
  &[
    FetchOpcode,
    ReadImm8(Tmp::T0),
    CondSkip {
      gate: Gate::C,
      skip: 2,
    },
    Internal,
    SetPc(PcSrc::Rel(Tmp::T0)),
    Commit,
  ],
  // 0x39 ADD HL,SP
  &[FetchOpcode, Internal, Commit],
  // 0x3A LD A,(HL-)
  &[FetchOpcode, Read8(Addr::HlDec, Tmp::T0), Commit],
  // 0x3B DEC SP
  &[FetchOpcode, Internal, Commit],
  // 0x3C INC A
  &[FetchOpcode, Commit],
  // 0x3D DEC A
  &[FetchOpcode, Commit],
  // 0x3E LD A,n
  &[FetchOpcode, ReadImm8(Tmp::T0), Commit],
  // 0x3F CCF
  &[FetchOpcode, Commit],
  // 0x40 LD B,B
  &[FetchOpcode, Commit],
  // 0x41 LD B,C
  &[FetchOpcode, Commit],
  // 0x42 LD B,D
  &[FetchOpcode, Commit],
  // 0x43 LD B,E
  &[FetchOpcode, Commit],
  // 0x44 LD B,H
  &[FetchOpcode, Commit],
  // 0x45 LD B,L
  &[FetchOpcode, Commit],
  // 0x46 LD B,(HL)
  &[FetchOpcode, Read8(Addr::Hl, Tmp::T0), Commit],
  // 0x47 LD B,A
  &[FetchOpcode, Commit],
  // 0x48 LD C,B
  &[FetchOpcode, Commit],
  // 0x49 LD C,C
  &[FetchOpcode, Commit],
  // 0x4A LD C,D
  &[FetchOpcode, Commit],
  // 0x4B LD C,E
  &[FetchOpcode, Commit],
  // 0x4C LD C,H
  &[FetchOpcode, Commit],
  // 0x4D LD C,L
  &[FetchOpcode, Commit],
  // 0x4E LD C,(HL)
  &[FetchOpcode, Read8(Addr::Hl, Tmp::T0), Commit],
  // 0x4F LD C,A
  &[FetchOpcode, Commit],
  // 0x50 LD D,B
  &[FetchOpcode, Commit],
  // 0x51 LD D,C
  &[FetchOpcode, Commit],
  // 0x52 LD D,D
  &[FetchOpcode, Commit],
  // 0x53 LD D,E
  &[FetchOpcode, Commit],
  // 0x54 LD D,H
  &[FetchOpcode, Commit],
  // 0x55 LD D,L
  &[FetchOpcode, Commit],
  // 0x56 LD D,(HL)
  &[FetchOpcode, Read8(Addr::Hl, Tmp::T0), Commit],
  // 0x57 LD D,A
  &[FetchOpcode, Commit],
  // 0x58 LD E,B
  &[FetchOpcode, Commit],
  // 0x59 LD E,C
  &[FetchOpcode, Commit],
  // 0x5A LD E,D
  &[FetchOpcode, Commit],
  // 0x5B LD E,E
  &[FetchOpcode, Commit],
  // 0x5C LD E,H
  &[FetchOpcode, Commit],
  // 0x5D LD E,L
  &[FetchOpcode, Commit],
  // 0x5E LD E,(HL)
  &[FetchOpcode, Read8(Addr::Hl, Tmp::T0), Commit],
  // 0x5F LD E,A
  &[FetchOpcode, Commit],
  // 0x60 LD H,B
  &[FetchOpcode, Commit],
  // 0x61 LD H,C
  &[FetchOpcode, Commit],
  // 0x62 LD H,D
  &[FetchOpcode, Commit],
  // 0x63 LD H,E
  &[FetchOpcode, Commit],
  // 0x64 LD H,H
  &[FetchOpcode, Commit],
  // 0x65 LD H,L
  &[FetchOpcode, Commit],
  // 0x66 LD H,(HL)
  &[FetchOpcode, Read8(Addr::Hl, Tmp::T0), Commit],
  // 0x67 LD H,A
  &[FetchOpcode, Commit],
  // 0x68 LD L,B
  &[FetchOpcode, Commit],
  // 0x69 LD L,C
  &[FetchOpcode, Commit],
  // 0x6A LD L,D
  &[FetchOpcode, Commit],
  // 0x6B LD L,E
  &[FetchOpcode, Commit],
  // 0x6C LD L,H
  &[FetchOpcode, Commit],
  // 0x6D LD L,L
  &[FetchOpcode, Commit],
  // 0x6E LD L,(HL)
  &[FetchOpcode, Read8(Addr::Hl, Tmp::T0), Commit],
  // 0x6F LD L,A
  &[FetchOpcode, Commit],
  // 0x70 LD (HL),B
  &[FetchOpcode, Write8(Addr::Hl, Src8::Reg(Reg8::B)), Commit],
  // 0x71 LD (HL),C
  &[FetchOpcode, Write8(Addr::Hl, Src8::Reg(Reg8::C)), Commit],
  // 0x72 LD (HL),D
  &[FetchOpcode, Write8(Addr::Hl, Src8::Reg(Reg8::D)), Commit],
  // 0x73 LD (HL),E
  &[FetchOpcode, Write8(Addr::Hl, Src8::Reg(Reg8::E)), Commit],
  // 0x74 LD (HL),H
  &[FetchOpcode, Write8(Addr::Hl, Src8::Reg(Reg8::H)), Commit],
  // 0x75 LD (HL),L
  &[FetchOpcode, Write8(Addr::Hl, Src8::Reg(Reg8::L)), Commit],
  // 0x76 HALT
  &[FetchOpcode, Commit],
  // 0x77 LD (HL),A
  &[FetchOpcode, Write8(Addr::Hl, Src8::Reg(Reg8::A)), Commit],
  // 0x78 LD A,B
  &[FetchOpcode, Commit],
  // 0x79 LD A,C
  &[FetchOpcode, Commit],
  // 0x7A LD A,D
  &[FetchOpcode, Commit],
  // 0x7B LD A,E
  &[FetchOpcode, Commit],
  // 0x7C LD A,H
  &[FetchOpcode, Commit],
  // 0x7D LD A,L
  &[FetchOpcode, Commit],
  // 0x7E LD A,(HL)
  &[FetchOpcode, Read8(Addr::Hl, Tmp::T0), Commit],
  // 0x7F LD A,A
  &[FetchOpcode, Commit],
  // 0x80 ADD A,B
  &[FetchOpcode, Commit],
  // 0x81 ADD A,C
  &[FetchOpcode, Commit],
  // 0x82 ADD A,D
  &[FetchOpcode, Commit],
  // 0x83 ADD A,E
  &[FetchOpcode, Commit],
  // 0x84 ADD A,H
  &[FetchOpcode, Commit],
  // 0x85 ADD A,L
  &[FetchOpcode, Commit],
  // 0x86 ADD A,(HL)
  &[FetchOpcode, Read8(Addr::Hl, Tmp::T0), Commit],
  // 0x87 ADD A,A
  &[FetchOpcode, Commit],
  // 0x88 ADC A,B
  &[FetchOpcode, Commit],
  // 0x89 ADC A,C
  &[FetchOpcode, Commit],
  // 0x8A ADC A,D
  &[FetchOpcode, Commit],
  // 0x8B ADC A,E
  &[FetchOpcode, Commit],
  // 0x8C ADC A,H
  &[FetchOpcode, Commit],
  // 0x8D ADC A,L
  &[FetchOpcode, Commit],
  // 0x8E ADC A,(HL)
  &[FetchOpcode, Read8(Addr::Hl, Tmp::T0), Commit],
  // 0x8F ADC A,A
  &[FetchOpcode, Commit],
  // 0x90 SUB A,B
  &[FetchOpcode, Commit],
  // 0x91 SUB A,C
  &[FetchOpcode, Commit],
  // 0x92 SUB A,D
  &[FetchOpcode, Commit],
  // 0x93 SUB A,E
  &[FetchOpcode, Commit],
  // 0x94 SUB A,H
  &[FetchOpcode, Commit],
  // 0x95 SUB A,L
  &[FetchOpcode, Commit],
  // 0x96 SUB A,(HL)
  &[FetchOpcode, Read8(Addr::Hl, Tmp::T0), Commit],
  // 0x97 SUB A,A
  &[FetchOpcode, Commit],
  // 0x98 SBC A,B
  &[FetchOpcode, Commit],
  // 0x99 SBC A,C
  &[FetchOpcode, Commit],
  // 0x9A SBC A,D
  &[FetchOpcode, Commit],
  // 0x9B SBC A,E
  &[FetchOpcode, Commit],
  // 0x9C SBC A,H
  &[FetchOpcode, Commit],
  // 0x9D SBC A,L
  &[FetchOpcode, Commit],
  // 0x9E SBC A,(HL)
  &[FetchOpcode, Read8(Addr::Hl, Tmp::T0), Commit],
  // 0x9F SBC A,A
  &[FetchOpcode, Commit],
  // 0xA0 AND A,B
  &[FetchOpcode, Commit],
  // 0xA1 AND A,C
  &[FetchOpcode, Commit],
  // 0xA2 AND A,D
  &[FetchOpcode, Commit],
  // 0xA3 AND A,E
  &[FetchOpcode, Commit],
  // 0xA4 AND A,H
  &[FetchOpcode, Commit],
  // 0xA5 AND A,L
  &[FetchOpcode, Commit],
  // 0xA6 AND A,(HL)
  &[FetchOpcode, Read8(Addr::Hl, Tmp::T0), Commit],
  // 0xA7 AND A,A
  &[FetchOpcode, Commit],
  // 0xA8 XOR A,B
  &[FetchOpcode, Commit],
  // 0xA9 XOR A,C
  &[FetchOpcode, Commit],
  // 0xAA XOR A,D
  &[FetchOpcode, Commit],
  // 0xAB XOR A,E
  &[FetchOpcode, Commit],
  // 0xAC XOR A,H
  &[FetchOpcode, Commit],
  // 0xAD XOR A,L
  &[FetchOpcode, Commit],
  // 0xAE XOR A,(HL)
  &[FetchOpcode, Read8(Addr::Hl, Tmp::T0), Commit],
  // 0xAF XOR A,A
  &[FetchOpcode, Commit],
  // 0xB0 OR A,B
  &[FetchOpcode, Commit],
  // 0xB1 OR A,C
  &[FetchOpcode, Commit],
  // 0xB2 OR A,D
  &[FetchOpcode, Commit],
  // 0xB3 OR A,E
  &[FetchOpcode, Commit],
  // 0xB4 OR A,H
  &[FetchOpcode, Commit],
  // 0xB5 OR A,L
  &[FetchOpcode, Commit],
  // 0xB6 OR A,(HL)
  &[FetchOpcode, Read8(Addr::Hl, Tmp::T0), Commit],
  // 0xB7 OR A,A
  &[FetchOpcode, Commit],
  // 0xB8 CP A,B
  &[FetchOpcode, Commit],
  // 0xB9 CP A,C
  &[FetchOpcode, Commit],
  // 0xBA CP A,D
  &[FetchOpcode, Commit],
  // 0xBB CP A,E
  &[FetchOpcode, Commit],
  // 0xBC CP A,H
  &[FetchOpcode, Commit],
  // 0xBD CP A,L
  &[FetchOpcode, Commit],
  // 0xBE CP A,(HL)
  &[FetchOpcode, Read8(Addr::Hl, Tmp::T0), Commit],
  // 0xBF CP A,A
  &[FetchOpcode, Commit],
  // 0xC0 RET NZ
  &[
    FetchOpcode,
    Internal,
    CondSkip {
      gate: Gate::Nz,
      skip: 4,
    },
    PopLo(Tmp::T0),
    PopHi(Tmp::T1),
    Internal,
    SetPc(PcSrc::Abs),
    Commit,
  ],
  // 0xC1 POP BC
  &[FetchOpcode, PopLo(Tmp::T0), PopHi(Tmp::T1), Commit],
  // 0xC2 JP NZ,nn
  &[
    FetchOpcode,
    ReadImm8(Tmp::T0),
    ReadImm8(Tmp::T1),
    CondSkip {
      gate: Gate::Nz,
      skip: 2,
    },
    Internal,
    SetPc(PcSrc::Abs),
    Commit,
  ],
  // 0xC3 JP nn
  &[
    FetchOpcode,
    ReadImm8(Tmp::T0),
    ReadImm8(Tmp::T1),
    Internal,
    SetPc(PcSrc::Abs),
    Commit,
  ],
  // 0xC4 CALL NZ,nn
  &[
    FetchOpcode,
    ReadImm8(Tmp::T0),
    ReadImm8(Tmp::T1),
    CondSkip {
      gate: Gate::Nz,
      skip: 4,
    },
    Internal,
    PushHi(Src8::PcHi),
    PushLo(Src8::PcLo),
    SetPc(PcSrc::Abs),
    Commit,
  ],
  // 0xC5 PUSH BC
  &[
    FetchOpcode,
    Internal,
    PushHi(Src8::Reg(Reg8::B)),
    PushLo(Src8::Reg(Reg8::C)),
    Commit,
  ],
  // 0xC6 ADD A,n
  &[FetchOpcode, ReadImm8(Tmp::T0), Commit],
  // 0xC7 RST 0x00
  &[
    FetchOpcode,
    Internal,
    PushHi(Src8::PcHi),
    PushLo(Src8::PcLo),
    SetPc(PcSrc::Vector(0x00)),
    Commit,
  ],
  // 0xC8 RET Z
  &[
    FetchOpcode,
    Internal,
    CondSkip {
      gate: Gate::Z,
      skip: 4,
    },
    PopLo(Tmp::T0),
    PopHi(Tmp::T1),
    Internal,
    SetPc(PcSrc::Abs),
    Commit,
  ],
  // 0xC9 RET
  &[
    FetchOpcode,
    PopLo(Tmp::T0),
    PopHi(Tmp::T1),
    Internal,
    SetPc(PcSrc::Abs),
    Commit,
  ],
  // 0xCA JP Z,nn
  &[
    FetchOpcode,
    ReadImm8(Tmp::T0),
    ReadImm8(Tmp::T1),
    CondSkip {
      gate: Gate::Z,
      skip: 2,
    },
    Internal,
    SetPc(PcSrc::Abs),
    Commit,
  ],
  // 0xCB PREFIX CB
  &[FetchOpcode, FetchCb, Commit],
  // 0xCC CALL Z,nn
  &[
    FetchOpcode,
    ReadImm8(Tmp::T0),
    ReadImm8(Tmp::T1),
    CondSkip {
      gate: Gate::Z,
      skip: 4,
    },
    Internal,
    PushHi(Src8::PcHi),
    PushLo(Src8::PcLo),
    SetPc(PcSrc::Abs),
    Commit,
  ],
  // 0xCD CALL nn
  &[
    FetchOpcode,
    ReadImm8(Tmp::T0),
    ReadImm8(Tmp::T1),
    Internal,
    PushHi(Src8::PcHi),
    PushLo(Src8::PcLo),
    SetPc(PcSrc::Abs),
    Commit,
  ],
  // 0xCE ADC A,n
  &[FetchOpcode, ReadImm8(Tmp::T0), Commit],
  // 0xCF RST 0x08
  &[
    FetchOpcode,
    Internal,
    PushHi(Src8::PcHi),
    PushLo(Src8::PcLo),
    SetPc(PcSrc::Vector(0x08)),
    Commit,
  ],
  // 0xD0 RET NC
  &[
    FetchOpcode,
    Internal,
    CondSkip {
      gate: Gate::Nc,
      skip: 4,
    },
    PopLo(Tmp::T0),
    PopHi(Tmp::T1),
    Internal,
    SetPc(PcSrc::Abs),
    Commit,
  ],
  // 0xD1 POP DE
  &[FetchOpcode, PopLo(Tmp::T0), PopHi(Tmp::T1), Commit],
  // 0xD2 JP NC,nn
  &[
    FetchOpcode,
    ReadImm8(Tmp::T0),
    ReadImm8(Tmp::T1),
    CondSkip {
      gate: Gate::Nc,
      skip: 2,
    },
    Internal,
    SetPc(PcSrc::Abs),
    Commit,
  ],
  // 0xD3 ILLEGAL
  &[FetchOpcode, Commit],
  // 0xD4 CALL NC,nn
  &[
    FetchOpcode,
    ReadImm8(Tmp::T0),
    ReadImm8(Tmp::T1),
    CondSkip {
      gate: Gate::Nc,
      skip: 4,
    },
    Internal,
    PushHi(Src8::PcHi),
    PushLo(Src8::PcLo),
    SetPc(PcSrc::Abs),
    Commit,
  ],
  // 0xD5 PUSH DE
  &[
    FetchOpcode,
    Internal,
    PushHi(Src8::Reg(Reg8::D)),
    PushLo(Src8::Reg(Reg8::E)),
    Commit,
  ],
  // 0xD6 SUB A,n
  &[FetchOpcode, ReadImm8(Tmp::T0), Commit],
  // 0xD7 RST 0x10
  &[
    FetchOpcode,
    Internal,
    PushHi(Src8::PcHi),
    PushLo(Src8::PcLo),
    SetPc(PcSrc::Vector(0x10)),
    Commit,
  ],
  // 0xD8 RET C
  &[
    FetchOpcode,
    Internal,
    CondSkip {
      gate: Gate::C,
      skip: 4,
    },
    PopLo(Tmp::T0),
    PopHi(Tmp::T1),
    Internal,
    SetPc(PcSrc::Abs),
    Commit,
  ],
  // 0xD9 RETI
  &[
    FetchOpcode,
    PopLo(Tmp::T0),
    PopHi(Tmp::T1),
    Internal,
    SetPc(PcSrc::Abs),
    Commit,
  ],
  // 0xDA JP C,nn
  &[
    FetchOpcode,
    ReadImm8(Tmp::T0),
    ReadImm8(Tmp::T1),
    CondSkip {
      gate: Gate::C,
      skip: 2,
    },
    Internal,
    SetPc(PcSrc::Abs),
    Commit,
  ],
  // 0xDB ILLEGAL
  &[FetchOpcode, Commit],
  // 0xDC CALL C,nn
  &[
    FetchOpcode,
    ReadImm8(Tmp::T0),
    ReadImm8(Tmp::T1),
    CondSkip {
      gate: Gate::C,
      skip: 4,
    },
    Internal,
    PushHi(Src8::PcHi),
    PushLo(Src8::PcLo),
    SetPc(PcSrc::Abs),
    Commit,
  ],
  // 0xDD ILLEGAL
  &[FetchOpcode, Commit],
  // 0xDE SBC A,n
  &[FetchOpcode, ReadImm8(Tmp::T0), Commit],
  // 0xDF RST 0x18
  &[
    FetchOpcode,
    Internal,
    PushHi(Src8::PcHi),
    PushLo(Src8::PcLo),
    SetPc(PcSrc::Vector(0x18)),
    Commit,
  ],
  // 0xE0 LDH (n),A
  &[
    FetchOpcode,
    ReadImm8(Tmp::T0),
    Write8(Addr::HighTemp, Src8::Reg(Reg8::A)),
    Commit,
  ],
  // 0xE1 POP HL
  &[FetchOpcode, PopLo(Tmp::T0), PopHi(Tmp::T1), Commit],
  // 0xE2 LDH (C),A
  &[FetchOpcode, Write8(Addr::HighC, Src8::Reg(Reg8::A)), Commit],
  // 0xE3 ILLEGAL
  &[FetchOpcode, Commit],
  // 0xE4 ILLEGAL
  &[FetchOpcode, Commit],
  // 0xE5 PUSH HL
  &[
    FetchOpcode,
    Internal,
    PushHi(Src8::Reg(Reg8::H)),
    PushLo(Src8::Reg(Reg8::L)),
    Commit,
  ],
  // 0xE6 AND A,n
  &[FetchOpcode, ReadImm8(Tmp::T0), Commit],
  // 0xE7 RST 0x20
  &[
    FetchOpcode,
    Internal,
    PushHi(Src8::PcHi),
    PushLo(Src8::PcLo),
    SetPc(PcSrc::Vector(0x20)),
    Commit,
  ],
  // 0xE8 ADD SP,e
  &[FetchOpcode, ReadImm8(Tmp::T0), Internal, Internal, Commit],
  // 0xE9 JP HL
  &[FetchOpcode, SetPc(PcSrc::HlPtr), Commit],
  // 0xEA LD (nn),A
  &[
    FetchOpcode,
    ReadImm8(Tmp::T0),
    ReadImm8(Tmp::T1),
    Write8(Addr::Temp16, Src8::Reg(Reg8::A)),
    Commit,
  ],
  // 0xEB ILLEGAL
  &[FetchOpcode, Commit],
  // 0xEC ILLEGAL
  &[FetchOpcode, Commit],
  // 0xED ILLEGAL
  &[FetchOpcode, Commit],
  // 0xEE XOR A,n
  &[FetchOpcode, ReadImm8(Tmp::T0), Commit],
  // 0xEF RST 0x28
  &[
    FetchOpcode,
    Internal,
    PushHi(Src8::PcHi),
    PushLo(Src8::PcLo),
    SetPc(PcSrc::Vector(0x28)),
    Commit,
  ],
  // 0xF0 LDH A,(n)
  &[
    FetchOpcode,
    ReadImm8(Tmp::T0),
    Read8(Addr::HighTemp, Tmp::T1),
    Commit,
  ],
  // 0xF1 POP AF
  &[FetchOpcode, PopLo(Tmp::T0), PopHi(Tmp::T1), Commit],
  // 0xF2 LDH A,(C)
  &[FetchOpcode, Read8(Addr::HighC, Tmp::T0), Commit],
  // 0xF3 DI
  &[FetchOpcode, Commit],
  // 0xF4 ILLEGAL
  &[FetchOpcode, Commit],
  // 0xF5 PUSH AF
  &[
    FetchOpcode,
    Internal,
    PushHi(Src8::Reg(Reg8::A)),
    PushLo(Src8::F),
    Commit,
  ],
  // 0xF6 OR A,n
  &[FetchOpcode, ReadImm8(Tmp::T0), Commit],
  // 0xF7 RST 0x30
  &[
    FetchOpcode,
    Internal,
    PushHi(Src8::PcHi),
    PushLo(Src8::PcLo),
    SetPc(PcSrc::Vector(0x30)),
    Commit,
  ],
  // 0xF8 LD HL,SP+e
  &[FetchOpcode, ReadImm8(Tmp::T0), Internal, Commit],
  // 0xF9 LD SP,HL
  &[FetchOpcode, Internal, Commit],
  // 0xFA LD A,(nn)
  &[
    FetchOpcode,
    ReadImm8(Tmp::T0),
    ReadImm8(Tmp::T1),
    Read8(Addr::Temp16, Tmp::T0),
    Commit,
  ],
  // 0xFB EI
  &[FetchOpcode, Commit],
  // 0xFC ILLEGAL
  &[FetchOpcode, Commit],
  // 0xFD ILLEGAL
  &[FetchOpcode, Commit],
  // 0xFE CP A,n
  &[FetchOpcode, ReadImm8(Tmp::T0), Commit],
  // 0xFF RST 0x38
  &[
    FetchOpcode,
    Internal,
    PushHi(Src8::PcHi),
    PushLo(Src8::PcLo),
    SetPc(PcSrc::Vector(0x38)),
    Commit,
  ],
];

/// CB opcodes. Each table starts at M3, after the prefix byte and the CB opcode fetch.
pub(crate) static CB: [&[MicroOp]; 256] = [
  // 0x00 RLC B
  &[Commit],
  // 0x01 RLC C
  &[Commit],
  // 0x02 RLC D
  &[Commit],
  // 0x03 RLC E
  &[Commit],
  // 0x04 RLC H
  &[Commit],
  // 0x05 RLC L
  &[Commit],
  // 0x06 RLC (HL)
  &[
    Read8(Addr::Hl, Tmp::T0),
    Write8(Addr::Hl, Src8::Alu),
    Commit,
  ],
  // 0x07 RLC A
  &[Commit],
  // 0x08 RRC B
  &[Commit],
  // 0x09 RRC C
  &[Commit],
  // 0x0A RRC D
  &[Commit],
  // 0x0B RRC E
  &[Commit],
  // 0x0C RRC H
  &[Commit],
  // 0x0D RRC L
  &[Commit],
  // 0x0E RRC (HL)
  &[
    Read8(Addr::Hl, Tmp::T0),
    Write8(Addr::Hl, Src8::Alu),
    Commit,
  ],
  // 0x0F RRC A
  &[Commit],
  // 0x10 RL B
  &[Commit],
  // 0x11 RL C
  &[Commit],
  // 0x12 RL D
  &[Commit],
  // 0x13 RL E
  &[Commit],
  // 0x14 RL H
  &[Commit],
  // 0x15 RL L
  &[Commit],
  // 0x16 RL (HL)
  &[
    Read8(Addr::Hl, Tmp::T0),
    Write8(Addr::Hl, Src8::Alu),
    Commit,
  ],
  // 0x17 RL A
  &[Commit],
  // 0x18 RR B
  &[Commit],
  // 0x19 RR C
  &[Commit],
  // 0x1A RR D
  &[Commit],
  // 0x1B RR E
  &[Commit],
  // 0x1C RR H
  &[Commit],
  // 0x1D RR L
  &[Commit],
  // 0x1E RR (HL)
  &[
    Read8(Addr::Hl, Tmp::T0),
    Write8(Addr::Hl, Src8::Alu),
    Commit,
  ],
  // 0x1F RR A
  &[Commit],
  // 0x20 SLA B
  &[Commit],
  // 0x21 SLA C
  &[Commit],
  // 0x22 SLA D
  &[Commit],
  // 0x23 SLA E
  &[Commit],
  // 0x24 SLA H
  &[Commit],
  // 0x25 SLA L
  &[Commit],
  // 0x26 SLA (HL)
  &[
    Read8(Addr::Hl, Tmp::T0),
    Write8(Addr::Hl, Src8::Alu),
    Commit,
  ],
  // 0x27 SLA A
  &[Commit],
  // 0x28 SRA B
  &[Commit],
  // 0x29 SRA C
  &[Commit],
  // 0x2A SRA D
  &[Commit],
  // 0x2B SRA E
  &[Commit],
  // 0x2C SRA H
  &[Commit],
  // 0x2D SRA L
  &[Commit],
  // 0x2E SRA (HL)
  &[
    Read8(Addr::Hl, Tmp::T0),
    Write8(Addr::Hl, Src8::Alu),
    Commit,
  ],
  // 0x2F SRA A
  &[Commit],
  // 0x30 SWAP B
  &[Commit],
  // 0x31 SWAP C
  &[Commit],
  // 0x32 SWAP D
  &[Commit],
  // 0x33 SWAP E
  &[Commit],
  // 0x34 SWAP H
  &[Commit],
  // 0x35 SWAP L
  &[Commit],
  // 0x36 SWAP (HL)
  &[
    Read8(Addr::Hl, Tmp::T0),
    Write8(Addr::Hl, Src8::Alu),
    Commit,
  ],
  // 0x37 SWAP A
  &[Commit],
  // 0x38 SRL B
  &[Commit],
  // 0x39 SRL C
  &[Commit],
  // 0x3A SRL D
  &[Commit],
  // 0x3B SRL E
  &[Commit],
  // 0x3C SRL H
  &[Commit],
  // 0x3D SRL L
  &[Commit],
  // 0x3E SRL (HL)
  &[
    Read8(Addr::Hl, Tmp::T0),
    Write8(Addr::Hl, Src8::Alu),
    Commit,
  ],
  // 0x3F SRL A
  &[Commit],
  // 0x40 BIT 0,B
  &[Commit],
  // 0x41 BIT 0,C
  &[Commit],
  // 0x42 BIT 0,D
  &[Commit],
  // 0x43 BIT 0,E
  &[Commit],
  // 0x44 BIT 0,H
  &[Commit],
  // 0x45 BIT 0,L
  &[Commit],
  // 0x46 BIT 0,(HL)
  &[Read8(Addr::Hl, Tmp::T0), Commit],
  // 0x47 BIT 0,A
  &[Commit],
  // 0x48 BIT 1,B
  &[Commit],
  // 0x49 BIT 1,C
  &[Commit],
  // 0x4A BIT 1,D
  &[Commit],
  // 0x4B BIT 1,E
  &[Commit],
  // 0x4C BIT 1,H
  &[Commit],
  // 0x4D BIT 1,L
  &[Commit],
  // 0x4E BIT 1,(HL)
  &[Read8(Addr::Hl, Tmp::T0), Commit],
  // 0x4F BIT 1,A
  &[Commit],
  // 0x50 BIT 2,B
  &[Commit],
  // 0x51 BIT 2,C
  &[Commit],
  // 0x52 BIT 2,D
  &[Commit],
  // 0x53 BIT 2,E
  &[Commit],
  // 0x54 BIT 2,H
  &[Commit],
  // 0x55 BIT 2,L
  &[Commit],
  // 0x56 BIT 2,(HL)
  &[Read8(Addr::Hl, Tmp::T0), Commit],
  // 0x57 BIT 2,A
  &[Commit],
  // 0x58 BIT 3,B
  &[Commit],
  // 0x59 BIT 3,C
  &[Commit],
  // 0x5A BIT 3,D
  &[Commit],
  // 0x5B BIT 3,E
  &[Commit],
  // 0x5C BIT 3,H
  &[Commit],
  // 0x5D BIT 3,L
  &[Commit],
  // 0x5E BIT 3,(HL)
  &[Read8(Addr::Hl, Tmp::T0), Commit],
  // 0x5F BIT 3,A
  &[Commit],
  // 0x60 BIT 4,B
  &[Commit],
  // 0x61 BIT 4,C
  &[Commit],
  // 0x62 BIT 4,D
  &[Commit],
  // 0x63 BIT 4,E
  &[Commit],
  // 0x64 BIT 4,H
  &[Commit],
  // 0x65 BIT 4,L
  &[Commit],
  // 0x66 BIT 4,(HL)
  &[Read8(Addr::Hl, Tmp::T0), Commit],
  // 0x67 BIT 4,A
  &[Commit],
  // 0x68 BIT 5,B
  &[Commit],
  // 0x69 BIT 5,C
  &[Commit],
  // 0x6A BIT 5,D
  &[Commit],
  // 0x6B BIT 5,E
  &[Commit],
  // 0x6C BIT 5,H
  &[Commit],
  // 0x6D BIT 5,L
  &[Commit],
  // 0x6E BIT 5,(HL)
  &[Read8(Addr::Hl, Tmp::T0), Commit],
  // 0x6F BIT 5,A
  &[Commit],
  // 0x70 BIT 6,B
  &[Commit],
  // 0x71 BIT 6,C
  &[Commit],
  // 0x72 BIT 6,D
  &[Commit],
  // 0x73 BIT 6,E
  &[Commit],
  // 0x74 BIT 6,H
  &[Commit],
  // 0x75 BIT 6,L
  &[Commit],
  // 0x76 BIT 6,(HL)
  &[Read8(Addr::Hl, Tmp::T0), Commit],
  // 0x77 BIT 6,A
  &[Commit],
  // 0x78 BIT 7,B
  &[Commit],
  // 0x79 BIT 7,C
  &[Commit],
  // 0x7A BIT 7,D
  &[Commit],
  // 0x7B BIT 7,E
  &[Commit],
  // 0x7C BIT 7,H
  &[Commit],
  // 0x7D BIT 7,L
  &[Commit],
  // 0x7E BIT 7,(HL)
  &[Read8(Addr::Hl, Tmp::T0), Commit],
  // 0x7F BIT 7,A
  &[Commit],
  // 0x80 RES 0,B
  &[Commit],
  // 0x81 RES 0,C
  &[Commit],
  // 0x82 RES 0,D
  &[Commit],
  // 0x83 RES 0,E
  &[Commit],
  // 0x84 RES 0,H
  &[Commit],
  // 0x85 RES 0,L
  &[Commit],
  // 0x86 RES 0,(HL)
  &[
    Read8(Addr::Hl, Tmp::T0),
    Write8(Addr::Hl, Src8::Alu),
    Commit,
  ],
  // 0x87 RES 0,A
  &[Commit],
  // 0x88 RES 1,B
  &[Commit],
  // 0x89 RES 1,C
  &[Commit],
  // 0x8A RES 1,D
  &[Commit],
  // 0x8B RES 1,E
  &[Commit],
  // 0x8C RES 1,H
  &[Commit],
  // 0x8D RES 1,L
  &[Commit],
  // 0x8E RES 1,(HL)
  &[
    Read8(Addr::Hl, Tmp::T0),
    Write8(Addr::Hl, Src8::Alu),
    Commit,
  ],
  // 0x8F RES 1,A
  &[Commit],
  // 0x90 RES 2,B
  &[Commit],
  // 0x91 RES 2,C
  &[Commit],
  // 0x92 RES 2,D
  &[Commit],
  // 0x93 RES 2,E
  &[Commit],
  // 0x94 RES 2,H
  &[Commit],
  // 0x95 RES 2,L
  &[Commit],
  // 0x96 RES 2,(HL)
  &[
    Read8(Addr::Hl, Tmp::T0),
    Write8(Addr::Hl, Src8::Alu),
    Commit,
  ],
  // 0x97 RES 2,A
  &[Commit],
  // 0x98 RES 3,B
  &[Commit],
  // 0x99 RES 3,C
  &[Commit],
  // 0x9A RES 3,D
  &[Commit],
  // 0x9B RES 3,E
  &[Commit],
  // 0x9C RES 3,H
  &[Commit],
  // 0x9D RES 3,L
  &[Commit],
  // 0x9E RES 3,(HL)
  &[
    Read8(Addr::Hl, Tmp::T0),
    Write8(Addr::Hl, Src8::Alu),
    Commit,
  ],
  // 0x9F RES 3,A
  &[Commit],
  // 0xA0 RES 4,B
  &[Commit],
  // 0xA1 RES 4,C
  &[Commit],
  // 0xA2 RES 4,D
  &[Commit],
  // 0xA3 RES 4,E
  &[Commit],
  // 0xA4 RES 4,H
  &[Commit],
  // 0xA5 RES 4,L
  &[Commit],
  // 0xA6 RES 4,(HL)
  &[
    Read8(Addr::Hl, Tmp::T0),
    Write8(Addr::Hl, Src8::Alu),
    Commit,
  ],
  // 0xA7 RES 4,A
  &[Commit],
  // 0xA8 RES 5,B
  &[Commit],
  // 0xA9 RES 5,C
  &[Commit],
  // 0xAA RES 5,D
  &[Commit],
  // 0xAB RES 5,E
  &[Commit],
  // 0xAC RES 5,H
  &[Commit],
  // 0xAD RES 5,L
  &[Commit],
  // 0xAE RES 5,(HL)
  &[
    Read8(Addr::Hl, Tmp::T0),
    Write8(Addr::Hl, Src8::Alu),
    Commit,
  ],
  // 0xAF RES 5,A
  &[Commit],
  // 0xB0 RES 6,B
  &[Commit],
  // 0xB1 RES 6,C
  &[Commit],
  // 0xB2 RES 6,D
  &[Commit],
  // 0xB3 RES 6,E
  &[Commit],
  // 0xB4 RES 6,H
  &[Commit],
  // 0xB5 RES 6,L
  &[Commit],
  // 0xB6 RES 6,(HL)
  &[
    Read8(Addr::Hl, Tmp::T0),
    Write8(Addr::Hl, Src8::Alu),
    Commit,
  ],
  // 0xB7 RES 6,A
  &[Commit],
  // 0xB8 RES 7,B
  &[Commit],
  // 0xB9 RES 7,C
  &[Commit],
  // 0xBA RES 7,D
  &[Commit],
  // 0xBB RES 7,E
  &[Commit],
  // 0xBC RES 7,H
  &[Commit],
  // 0xBD RES 7,L
  &[Commit],
  // 0xBE RES 7,(HL)
  &[
    Read8(Addr::Hl, Tmp::T0),
    Write8(Addr::Hl, Src8::Alu),
    Commit,
  ],
  // 0xBF RES 7,A
  &[Commit],
  // 0xC0 SET 0,B
  &[Commit],
  // 0xC1 SET 0,C
  &[Commit],
  // 0xC2 SET 0,D
  &[Commit],
  // 0xC3 SET 0,E
  &[Commit],
  // 0xC4 SET 0,H
  &[Commit],
  // 0xC5 SET 0,L
  &[Commit],
  // 0xC6 SET 0,(HL)
  &[
    Read8(Addr::Hl, Tmp::T0),
    Write8(Addr::Hl, Src8::Alu),
    Commit,
  ],
  // 0xC7 SET 0,A
  &[Commit],
  // 0xC8 SET 1,B
  &[Commit],
  // 0xC9 SET 1,C
  &[Commit],
  // 0xCA SET 1,D
  &[Commit],
  // 0xCB SET 1,E
  &[Commit],
  // 0xCC SET 1,H
  &[Commit],
  // 0xCD SET 1,L
  &[Commit],
  // 0xCE SET 1,(HL)
  &[
    Read8(Addr::Hl, Tmp::T0),
    Write8(Addr::Hl, Src8::Alu),
    Commit,
  ],
  // 0xCF SET 1,A
  &[Commit],
  // 0xD0 SET 2,B
  &[Commit],
  // 0xD1 SET 2,C
  &[Commit],
  // 0xD2 SET 2,D
  &[Commit],
  // 0xD3 SET 2,E
  &[Commit],
  // 0xD4 SET 2,H
  &[Commit],
  // 0xD5 SET 2,L
  &[Commit],
  // 0xD6 SET 2,(HL)
  &[
    Read8(Addr::Hl, Tmp::T0),
    Write8(Addr::Hl, Src8::Alu),
    Commit,
  ],
  // 0xD7 SET 2,A
  &[Commit],
  // 0xD8 SET 3,B
  &[Commit],
  // 0xD9 SET 3,C
  &[Commit],
  // 0xDA SET 3,D
  &[Commit],
  // 0xDB SET 3,E
  &[Commit],
  // 0xDC SET 3,H
  &[Commit],
  // 0xDD SET 3,L
  &[Commit],
  // 0xDE SET 3,(HL)
  &[
    Read8(Addr::Hl, Tmp::T0),
    Write8(Addr::Hl, Src8::Alu),
    Commit,
  ],
  // 0xDF SET 3,A
  &[Commit],
  // 0xE0 SET 4,B
  &[Commit],
  // 0xE1 SET 4,C
  &[Commit],
  // 0xE2 SET 4,D
  &[Commit],
  // 0xE3 SET 4,E
  &[Commit],
  // 0xE4 SET 4,H
  &[Commit],
  // 0xE5 SET 4,L
  &[Commit],
  // 0xE6 SET 4,(HL)
  &[
    Read8(Addr::Hl, Tmp::T0),
    Write8(Addr::Hl, Src8::Alu),
    Commit,
  ],
  // 0xE7 SET 4,A
  &[Commit],
  // 0xE8 SET 5,B
  &[Commit],
  // 0xE9 SET 5,C
  &[Commit],
  // 0xEA SET 5,D
  &[Commit],
  // 0xEB SET 5,E
  &[Commit],
  // 0xEC SET 5,H
  &[Commit],
  // 0xED SET 5,L
  &[Commit],
  // 0xEE SET 5,(HL)
  &[
    Read8(Addr::Hl, Tmp::T0),
    Write8(Addr::Hl, Src8::Alu),
    Commit,
  ],
  // 0xEF SET 5,A
  &[Commit],
  // 0xF0 SET 6,B
  &[Commit],
  // 0xF1 SET 6,C
  &[Commit],
  // 0xF2 SET 6,D
  &[Commit],
  // 0xF3 SET 6,E
  &[Commit],
  // 0xF4 SET 6,H
  &[Commit],
  // 0xF5 SET 6,L
  &[Commit],
  // 0xF6 SET 6,(HL)
  &[
    Read8(Addr::Hl, Tmp::T0),
    Write8(Addr::Hl, Src8::Alu),
    Commit,
  ],
  // 0xF7 SET 6,A
  &[Commit],
  // 0xF8 SET 7,B
  &[Commit],
  // 0xF9 SET 7,C
  &[Commit],
  // 0xFA SET 7,D
  &[Commit],
  // 0xFB SET 7,E
  &[Commit],
  // 0xFC SET 7,H
  &[Commit],
  // 0xFD SET 7,L
  &[Commit],
  // 0xFE SET 7,(HL)
  &[
    Read8(Addr::Hl, Tmp::T0),
    Write8(Addr::Hl, Src8::Alu),
    Commit,
  ],
  // 0xFF SET 7,A
  &[Commit],
];

#[cfg(test)]
mod tests {
  use super::*;

  /// The expected trace of every entry, one line per opcode. See its header.
  const EXPECTED: &str = include_str!("micro_expected.txt");

  fn tmp(t: Tmp) -> &'static str {
    match t {
      Tmp::T0 => "T0",
      Tmp::T1 => "T1",
    }
  }

  fn addr(a: Addr) -> &'static str {
    match a {
      Addr::Pc => "PC",
      Addr::Bc => "BC",
      Addr::De => "DE",
      Addr::Hl => "HL",
      Addr::HlInc => "HL+",
      Addr::HlDec => "HL-",
      Addr::Temp16 => "T1T0",
      Addr::Temp16Plus1 => "T1T0+1",
      Addr::HighTemp => "FF00+T0",
      Addr::HighC => "FF00+C",
    }
  }

  fn src(s: Src8) -> String {
    match s {
      Src8::Reg(r) => format!("{r:?}"),
      Src8::F => "F".into(),
      Src8::Temp(t) => tmp(t).into(),
      Src8::Alu => "ALU".into(),
      Src8::PcHi => "PCH".into(),
      Src8::PcLo => "PCL".into(),
      Src8::SpHi => "SPH".into(),
      Src8::SpLo => "SPL".into(),
    }
  }

  fn pc_src(p: PcSrc) -> String {
    match p {
      PcSrc::Abs => "T1T0".into(),
      PcSrc::Rel(t) => format!("PC+{}", tmp(t)),
      PcSrc::HlPtr => "HL".into(),
      PcSrc::Vector(v) => format!("0x{v:02X}"),
    }
  }

  fn gate(g: Gate) -> &'static str {
    match g {
      Gate::Nz => "NZ",
      Gate::Z => "Z",
      Gate::Nc => "NC",
      Gate::C => "C",
      Gate::IrqClear => "IRQCLEAR",
    }
  }

  /// Text of a bus-access micro-op, or `None` for a zero-cost one.
  fn item(op: MicroOp) -> Option<String> {
    Some(match op {
      FetchOpcode | FetchCb => "F:PC".into(),
      ReadImm8(t) => format!("R:PC->{}", tmp(t)),
      Read8(a, t) => format!("R:{}->{}", addr(a), tmp(t)),
      Write8(a, s) => format!("W:{}={}", addr(a), src(s)),
      PushHi(s) => format!("W:SP-1={}", src(s)),
      PushLo(s) => format!("W:SP-2={}", src(s)),
      PopLo(t) => format!("R:SP->{}", tmp(t)),
      PopHi(t) => format!("R:SP+1->{}", tmp(t)),
      Internal => "I".into(),
      _ => return None,
    })
  }

  /// The M-cycles of `ops`, numbered from `first_m`. A zero-cost `SetPc`
  /// joins the M-cycle before it.
  fn groups(ops: &[MicroOp], first_m: usize) -> String {
    let mut cycles: Vec<Vec<String>> = Vec::new();
    for &op in ops {
      if let Some(text) = item(op) {
        cycles.push(vec![text]);
      } else if let SetPc(p) = op {
        if let Some(last) = cycles.last_mut() {
          last.push(format!("PC<-{}", pc_src(p)));
        }
      }
    }
    if cycles.is_empty() {
      return "(none)".into();
    }
    cycles
      .iter()
      .enumerate()
      .map(|(i, items)| format!("M{} {}", first_m + i, items.join(", ")))
      .collect::<Vec<_>>()
      .join(" ; ")
  }

  /// The trace of one entry. A conditional is `cond G :: taken || not taken`.
  fn body(ops: &[MicroOp], first_m: usize) -> String {
    if let Some(at) = ops.iter().position(|op| matches!(op, CondSkip { .. })) {
      let CondSkip { gate: g, skip } = ops[at] else {
        unreachable!("position matched CondSkip")
      };
      let taken: Vec<MicroOp> = ops
        .iter()
        .copied()
        .filter(|op| !matches!(op, CondSkip { .. }))
        .collect();
      let mut not_taken = ops[..at].to_vec();
      not_taken.extend_from_slice(&ops[at + 1 + usize::from(skip)..]);
      return format!(
        "cond {} :: {} || {}",
        gate(g),
        groups(&taken, first_m),
        groups(&not_taken, first_m)
      );
    }
    groups(ops, first_m)
  }

  #[test]
  fn every_entry_matches_its_expected_trace() {
    let mut seen = [[false; 256]; 2];
    for line in EXPECTED
      .lines()
      .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
    {
      let (head, rest) = line.split_once(" :: ").expect("trace separator");
      let mut words = head.split(' ');
      let kind = words.next().expect("kind");
      let op = u8::from_str_radix(
        words.next().expect("opcode").trim_start_matches("0x"),
        16,
      )
      .expect("hex opcode");
      let trace = rest.split("  # cite").next().expect("trace").trim_end();
      let (table, first_m, row) = match kind {
        "BASE" => (&BASE, 1, 0),
        "CB" => (&CB, 3, 1),
        other => panic!("unknown kind {other}"),
      };
      assert_eq!(
        body(table[usize::from(op)], first_m),
        trace,
        "{kind} {op:#04X}"
      );
      assert!(!seen[row][usize::from(op)], "{kind} {op:#04X} listed twice");
      seen[row][usize::from(op)] = true;
    }
    assert!(
      seen.iter().flatten().all(|&s| s),
      "every opcode has one line"
    );
  }

  #[test]
  fn tables_have_the_expected_shape() {
    for (op, ops) in BASE.iter().enumerate() {
      assert_eq!(
        ops.first(),
        Some(&FetchOpcode),
        "BASE {op:#04X} starts at M1"
      );
      assert_eq!(ops.last(), Some(&Commit), "BASE {op:#04X} ends with Commit");
    }
    for (op, ops) in CB.iter().enumerate() {
      assert!(
        !ops.iter().any(|o| matches!(o, FetchOpcode | FetchCb)),
        "CB {op:#04X} has no fetch of its own"
      );
      assert_eq!(ops.last(), Some(&Commit), "CB {op:#04X} ends with Commit");
    }
  }
}
