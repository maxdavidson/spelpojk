//! The micro-op executor (micro-op plan, phase 2).
//!
//! `step` runs one instruction by walking its table in `micro.rs`. Each
//! micro-op that takes an M-cycle makes its bus access in that M-cycle, and
//! the register and flag work is `commit`, which makes no bus access. The
//! legacy `tick` is still the reference: `cpu::step_tests` checks that the two
//! make the same accesses in the same order.
//!
//! Halt, the halt bug and interrupt dispatch stay on the legacy path until
//! phase 4, so `step` hands them to `tick`.

use super::micro::{Addr, BASE, CB, Gate, MicroOp, PcSrc, Src8, Tmp};
use super::{Bus, CPU, CbOp, Flags, Instruction, MCycles, Reg8, RotDir};

/// Index of a temporary in the two-byte temp array.
fn slot(tmp: Tmp) -> usize {
  match tmp {
    Tmp::T0 => 0,
    Tmp::T1 => 1,
  }
}

/// The instruction a table run executes. `cb` is the CB opcode, when the run
/// went through the CB table; `t` holds the operand bytes read so far.
fn instruction_of(op: u8, cb: Option<u8>, t: [u8; 2]) -> Instruction {
  match cb {
    Some(cb_op) => Instruction::decode(0xCB, [cb_op, 0]),
    None => Instruction::decode(op, t),
  }
}

impl CPU {
  /// Run one instruction through its micro-op table. Returns the M-cycles it
  /// took, as the table counts them.
  #[allow(dead_code)] // The engine still calls `tick`; phase 3 switches it.
  pub(crate) fn step(&mut self, bus: &mut Bus) -> MCycles {
    // The EI latch applies at the top of an instruction, as in `tick`.
    if self.ime_pending {
      self.ime = true;
      self.ime_pending = false;
    }
    if self.halt || self.halt_bug || (self.ime && Self::irq_pending(bus)) {
      return self.tick(bus);
    }

    // M1: the opcode fetch. The table's first entry is this fetch.
    bus.set_m_cycle(1);
    let op = bus.read(self.pc);
    self.pc = self.pc.wrapping_add(1);

    let mut ops: &[MicroOp] = &BASE[usize::from(op)];
    let mut idx = 1;
    let mut m: u32 = 1;
    let mut cb: Option<u8> = None;
    let mut t = [0u8; 2];
    // The value of the last memory read: what `commit` works from for a
    // memory operand.
    let mut read = 0u8;
    // `commit` runs once per instruction, at the first ALU write or at the
    // table's `Commit`, whichever comes first.
    let mut committed = false;
    let mut alu: Option<u8> = None;

    while idx < ops.len() {
      let micro = ops[idx];
      idx += 1;
      match micro {
        // Only the table's first entry, which `op` already covers.
        MicroOp::FetchOpcode => {}
        MicroOp::FetchCb => {
          m += 1;
          bus.set_m_cycle(m);
          let cb_op = bus.read(self.pc);
          self.pc = self.pc.wrapping_add(1);
          cb = Some(cb_op);
          ops = &CB[usize::from(cb_op)];
          idx = 0;
        }
        MicroOp::ReadImm8(tmp) => {
          m += 1;
          bus.set_m_cycle(m);
          t[slot(tmp)] = bus.read(self.pc);
          self.pc = self.pc.wrapping_add(1);
        }
        MicroOp::Read8(a, tmp) => {
          m += 1;
          bus.set_m_cycle(m);
          read = bus.read(self.resolve(a, t));
          t[slot(tmp)] = read;
          self.advance_hl(a);
        }
        MicroOp::Write8(a, s) => {
          m += 1;
          bus.set_m_cycle(m);
          if matches!(s, Src8::Alu) && !committed {
            alu = self.commit(bus, instruction_of(op, cb, t), read, t);
            committed = true;
          }
          let value = self.source(s, t, alu);
          let addr = self.resolve(a, t);
          bus.write(addr, value);
          self.advance_hl(a);
        }
        MicroOp::PushHi(s) | MicroOp::PushLo(s) => {
          m += 1;
          bus.set_m_cycle(m);
          self.sp = self.sp.wrapping_sub(1);
          let value = self.source(s, t, alu);
          bus.write(self.sp, value);
        }
        MicroOp::PopLo(tmp) | MicroOp::PopHi(tmp) => {
          m += 1;
          bus.set_m_cycle(m);
          t[slot(tmp)] = bus.read(self.sp);
          self.sp = self.sp.wrapping_add(1);
        }
        MicroOp::Internal => m += 1,
        MicroOp::CondSkip { gate, skip } => {
          if !self.gate_holds(gate, bus) {
            idx += usize::from(skip);
          }
        }
        MicroOp::SetPc(p) => {
          self.pc = match p {
            PcSrc::Abs => u16::from_le_bytes(t),
            PcSrc::Rel(tmp) => {
              self.pc.wrapping_add_signed(i16::from(t[slot(tmp)] as i8))
            }
            PcSrc::HlPtr => self.hl(),
            PcSrc::Vector(v) => u16::from(v),
          };
        }
        MicroOp::SampleIrq => {}
        MicroOp::StopEffect => {
          // A pending interrupt makes the padding byte the next opcode: the
          // CondSkip above left PC on that byte, so nothing else to undo.
          bus.reset_div();
          bus.perform_speed_switch();
        }
        MicroOp::Commit => {
          if !committed {
            alu = self.commit(bus, instruction_of(op, cb, t), read, t);
            committed = true;
          }
        }
      }
    }
    MCycles(m)
  }

  /// The address a micro-op reads or writes.
  fn resolve(&self, a: Addr, t: [u8; 2]) -> u16 {
    match a {
      Addr::Bc => self.bc(),
      Addr::De => self.de(),
      Addr::Hl | Addr::HlInc | Addr::HlDec => self.hl(),
      Addr::Temp16 => u16::from_le_bytes(t),
      Addr::Temp16Plus1 => u16::from_le_bytes(t).wrapping_add(1),
      Addr::HighTemp => 0xFF00 | u16::from(t[0]),
      Addr::HighC => 0xFF00 | u16::from(self.c),
    }
  }

  /// The `(HL+)` and `(HL-)` forms step HL after their access.
  fn advance_hl(&mut self, a: Addr) {
    match a {
      Addr::HlInc => self.set_hl(self.hl().wrapping_add(1)),
      Addr::HlDec => self.set_hl(self.hl().wrapping_sub(1)),
      _ => {}
    }
  }

  /// The byte a write or a push carries.
  fn source(&self, s: Src8, t: [u8; 2], alu: Option<u8>) -> u8 {
    match s {
      Src8::Reg(r) => self.read_reg(r),
      Src8::F => self.f.bits(),
      Src8::Temp(tmp) => t[slot(tmp)],
      Src8::Alu => alu.expect("an ALU write follows its commit"),
      Src8::PcHi => (self.pc >> 8) as u8,
      Src8::PcLo => self.pc as u8,
      Src8::SpHi => (self.sp >> 8) as u8,
      Src8::SpLo => self.sp as u8,
    }
  }

  fn gate_holds(&self, gate: Gate, bus: &Bus) -> bool {
    match gate {
      Gate::Nz => !self.f.contains(Flags::Z),
      Gate::Z => self.f.contains(Flags::Z),
      Gate::Nc => !self.f.contains(Flags::C),
      Gate::C => self.f.contains(Flags::C),
      Gate::IrqClear => !bus.irq_pending_untraced(),
    }
  }

  /// The register and flag effects of an instruction, with the bytes it needs
  /// already in hand: `read` is the value of its last memory read, and the
  /// operands are in `instr`, and the bytes a pop read are in `t`. Makes no
  /// bus access. For a read-modify-write on
  /// (HL), returns the value the table writes back.
  fn commit(
    &mut self,
    bus: &Bus,
    instr: Instruction,
    read: u8,
    t: [u8; 2],
  ) -> Option<u8> {
    // The value of an 8-bit operand: the memory read for (HL), else the register.
    let operand = |cpu: &Self, r: Reg8| {
      if r == Reg8::HL { read } else { cpu.read_reg(r) }
    };
    match instr {
      Instruction::Nop | Instruction::Undefined(_) => {}
      Instruction::Halt => {
        if !self.ime && bus.irq_pending_untraced() {
          self.halt_bug = true;
        } else {
          self.halt = true;
        }
      }
      // The padding byte, the speed switch and the DIV reset are the table's
      // `StopEffect` and `CondSkip`.
      Instruction::Stop => {}
      Instruction::Reti => self.ime = true,
      Instruction::Di => {
        self.ime = false;
        self.ime_pending = false;
      }
      Instruction::Ei => self.ime_pending = true,
      Instruction::Daa => self.daa(),
      Instruction::Cpl => {
        self.a = !self.a;
        self.f.insert(Flags::N | Flags::H);
      }
      Instruction::Scf => {
        self.f.remove(Flags::N | Flags::H);
        self.f.insert(Flags::C);
      }
      Instruction::Ccf => {
        self.f.remove(Flags::N | Flags::H);
        self.f.set(Flags::C, !self.f.contains(Flags::C));
      }

      Instruction::LdRrN16(rr, v) => self.set_r16(rr, v),
      Instruction::LdR8N(r, v) => {
        if r != Reg8::HL {
          self.write_reg(r, v);
        }
      }
      Instruction::LdR8R8(d, s) => {
        let v = operand(self, s);
        if d != Reg8::HL {
          self.write_reg(d, v);
        }
      }
      // Stores: the table writes the byte.
      Instruction::LdA16Sp(_)
      | Instruction::LdA16R(_)
      | Instruction::LdBCA
      | Instruction::LdDEA
      | Instruction::LdHlIncA
      | Instruction::LdHlDecA
      | Instruction::LdhStore(_)
      | Instruction::LdhCStore => {}
      // Loads: the byte the table read into A.
      Instruction::LdRA16(_)
      | Instruction::LdABC
      | Instruction::LdADE
      | Instruction::LdAHlInc
      | Instruction::LdAHlDec
      | Instruction::LdhLoad(_)
      | Instruction::LdhCLoad => self.a = read,

      Instruction::AluR8(al, r) => {
        let v = operand(self, r);
        self.alu(al, v);
      }
      Instruction::AluN(al, v) => self.alu(al, v),

      Instruction::Rlca => {
        let v = self.a;
        self.a = self.rot_a(v, RotDir::Left, (v >> 7) & 1);
      }
      Instruction::Rrca => {
        let v = self.a;
        self.a = self.rot_a(v, RotDir::Right, v & 1);
      }
      Instruction::Rla => {
        let v = self.a;
        let carry = u8::from(self.f.contains(Flags::C));
        self.a = self.rot_a(v, RotDir::Left, carry);
      }
      Instruction::Rra => {
        let v = self.a;
        let carry = u8::from(self.f.contains(Flags::C));
        self.a = self.rot_a(v, RotDir::Right, carry);
      }

      // Control flow and the stack: the table sets PC and moves SP.
      Instruction::Jp(_)
      | Instruction::JpCond(..)
      | Instruction::JpHl
      | Instruction::Call(_)
      | Instruction::CallCond(..)
      | Instruction::Ret
      | Instruction::RetCond(_)
      | Instruction::Rst(_)
      | Instruction::Jr(_)
      | Instruction::JrCond(..)
      | Instruction::Push(_) => {}
      Instruction::Pop(rr) => {
        let v = u16::from_le_bytes(t);
        self.set_r16(rr, v);
      }

      Instruction::AddHl(rr) => self.add_hl(self.get_r16(rr)),
      Instruction::IncRr(rr) => {
        let v = self.get_r16(rr);
        self.set_r16(rr, v.wrapping_add(1));
      }
      Instruction::DecRr(rr) => {
        let v = self.get_r16(rr);
        self.set_r16(rr, v.wrapping_sub(1));
      }
      Instruction::LdSpHl => self.sp = self.hl(),
      Instruction::LdHlSpR8(n) => {
        let sp = self.sp;
        self.add_sp_flags(sp, n);
        self.set_hl(sp.wrapping_add_signed(i16::from(n)));
      }
      Instruction::AddSp(n) => self.add_sp(n),

      Instruction::IncR8(r) => {
        let v = operand(self, r);
        let r2 = v.wrapping_add(1);
        self.f.set(Flags::Z, r2 == 0);
        self.f.remove(Flags::N);
        self.f.set(Flags::H, (v & 0x0F) == 0x0F);
        if r == Reg8::HL {
          return Some(r2);
        }
        self.write_reg(r, r2);
      }
      Instruction::DecR8(r) => {
        let v = operand(self, r);
        let r2 = v.wrapping_sub(1);
        self.f.set(Flags::Z, r2 == 0);
        self.f.insert(Flags::N);
        #[allow(clippy::verbose_bit_mask)]
        self.f.set(Flags::H, (v & 0x0F) == 0);
        if r == Reg8::HL {
          return Some(r2);
        }
        self.write_reg(r, r2);
      }

      Instruction::Cb(cb_op, r) => {
        let v = operand(self, r);
        let out = if let CbOp::Bit(b) = cb_op {
          self.test_bit(v, b);
          return None;
        } else {
          match cb_op {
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
            CbOp::Sra => self.rot_cb(v, RotDir::Right, (v >> 7) & 1),
            CbOp::Swap => {
              let r2 = v.rotate_left(4);
              self.f.set(Flags::Z, r2 == 0);
              self.f.remove(Flags::N | Flags::H | Flags::C);
              r2
            }
            CbOp::Srl => self.rot_cb(v, RotDir::Right, 0),
            CbOp::Set(b) => v | (1 << b),
            CbOp::Res(b) => v & !(1 << b),
            CbOp::Bit(_) => unreachable!("BIT returned above"),
          }
        };
        if r == Reg8::HL {
          return Some(out);
        }
        self.write_reg(r, out);
      }
    }
    None
  }
}
