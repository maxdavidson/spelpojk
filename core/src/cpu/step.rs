//! The micro-op executor (micro-op plan, phase 2).
//!
//! `step` runs one instruction by walking its table in `micro.rs`. Each
//! micro-op that takes an M-cycle makes its bus access in that M-cycle, and
//! the register and flag work is `commit`, which makes no bus access. The
//! legacy `tick` is still the reference: `cpu::step_tests` checks that the two
//! make the same accesses in the same order.
//!
//! Halt, the halt bug and interrupt dispatch are micro-ops too (phase 4). The
//! engine calls `step_mcycle` once per M-cycle.

use super::micro::{
  Addr, BASE, CB, DISPATCH, Gate, MicroOp, PcSrc, Src8, Tmp, WAKE,
};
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

/// Tell the OAM bug about a CPU access. It acts only on $FE00-$FEFF.
fn oam_touch(bus: &mut Bus, addr: u16, write: bool) {
  if (0xFE00..=0xFEFF).contains(&addr) {
    bus.oam_bug(write);
  }
}

/// The read-with-increment OAM bug trigger (see `Memory::oam_bug_read_idu`):
/// the first read of POP, RET and RETI, and LD A,(HL+) and LD A,(HL-).
fn oam_touch_idu(bus: &mut Bus, addr: u16) {
  if (0xFE00..=0xFEFF).contains(&addr) {
    bus.oam_bug_idu();
  }
}

/// M-cycles a speed switch holds the CPU in HALT: SameBoy's $20008 T-cycles,
/// less the M-cycle STOP spends itself (fitted to Gambatte's speedchange).
const SPEED_SWITCH_HALT: u32 = 0x20008 / 4 - 1;

/// `switch_halt` value for a STOP with no speed switch. The halt it starts
/// ends on a button (a P10-P13 line going low), not on a count or an
/// interrupt. `switch_halt` is a counter, so this value is the sentinel that
/// marks the mode; save states carry it unchanged.
const STOP_WAIT: u32 = u32::MAX;

/// Whether a micro-op takes an M-cycle. The others ride along in the M-cycle
/// before them.
fn costs_mcycle(micro: MicroOp) -> bool {
  matches!(
    micro,
    MicroOp::FetchOpcode
      | MicroOp::FetchCb
      | MicroOp::ReadImm8(_)
      | MicroOp::Read8(..)
      | MicroOp::Write8(..)
      | MicroOp::PushHi(_)
      | MicroOp::PushLo(_)
      | MicroOp::PopLo(_)
      | MicroOp::PopHi(_)
      | MicroOp::Internal
  )
}

/// An instruction part-way through its table, held in `step_with`.
#[derive(Clone, Copy)]
struct InFlight {
  op: u8,
  cb: Option<u8>,
  ops: &'static [MicroOp],
  idx: usize,
  m: u32,
  t: [u8; 2],
  read: u8,
  committed: bool,
  alu: Option<u8>,
  /// Interrupt requests a dispatch is serving (IE, then IE & IF).
  queue: u8,
  /// True while the frame runs `DISPATCH` rather than an opcode's table.
  dispatching: bool,
}

/// What the next M-cycle starts with.
enum Start {
  /// Halted with nothing to wake for: one idle M-cycle.
  Idle,
  /// Woken from halt: the wake M-cycle, then dispatch (IME set) or a fetch.
  Wake,
  /// An opcode fetch.
  Fetch,
}

/// A frame that runs a fixed table: dispatch, or a halt wake.
fn table_frame(ops: &'static [MicroOp], dispatching: bool) -> InFlight {
  InFlight {
    op: 0,
    cb: None,
    ops,
    idx: 0,
    m: 0,
    t: [0; 2],
    read: 0,
    committed: true,
    alu: None,
    queue: 0,
    dispatching,
  }
}

impl CPU {
  /// Run one instruction to its end, and return its M-cycles. The engine runs
  /// `step_with`; this is for the oracle tests.
  #[allow(dead_code)]
  pub(crate) fn step(&mut self, bus: &mut Bus) -> MCycles {
    let mut total = 0;
    self.step_with(bus, |_| total += 1);
    MCycles(total)
  }

  /// Run one instruction to its end. `tick` is called once per M-cycle the
  /// instruction spends, after the M-cycle's bus access and before the next
  /// one's: the engine runs the devices there. The instruction state lives in
  /// locals for the whole instruction.
  pub(crate) fn step_with<F: FnMut(&mut Bus)>(
    &mut self,
    bus: &mut Bus,
    mut tick: F,
  ) {
    let (mut f, mut spent) = match self.start(bus) {
      Start::Idle => {
        tick(bus);
        return;
      }
      Start::Wake => (table_frame(WAKE, false), 0),
      Start::Fetch => (self.fetch(bus), 1),
    };

    loop {
      if f.idx >= f.ops.len() {
        // An instruction that ends with IME set and a request pending is
        // followed by dispatch, which starts only now. That is what gives EI
        // its one-instruction delay.
        if !f.dispatching
          && !self.locked
          && self.ime
          && bus.irq_pending_untraced()
        {
          f = table_frame(DISPATCH, true);
          continue;
        }
        if spent > 0 {
          tick(bus);
        }
        return;
      }
      let micro = f.ops[f.idx];
      if costs_mcycle(micro) && spent > 0 {
        tick(bus);
        spent = 0;
      }
      f.idx += 1;
      if costs_mcycle(micro) {
        f.m += 1;
        spent += 1;
        bus.set_m_cycle(f.m);
      }
      match micro {
        // The fetch is done, in the call that starts the instruction.
        MicroOp::FetchOpcode => {}
        MicroOp::Internal => {
          // INC rr and DEC rr put the register on the address bus during their
          // idle M-cycle (the IDU). That is an OAM bug trigger (Pan Docs).
          let inc_dec_rr =
            f.cb.is_none() && f.op < 0x40 && matches!(f.op & 0x0F, 0x03 | 0x0B);
          if inc_dec_rr {
            let rr = match f.op >> 4 {
              0 => self.bc(),
              1 => self.de(),
              2 => self.hl(),
              _ => self.sp,
            };
            oam_touch(bus, rr, true);
          }
          // PUSH, CALL and RST spend an idle M-cycle with SP on the bus, before
          // their pushes.
          let stack_idle = f.cb.is_none()
            && (f.op & 0xCF == 0xC5
              || f.op & 0xC7 == 0xC7
              || matches!(f.op, 0xC4 | 0xCC | 0xCD | 0xD4 | 0xDC));
          if stack_idle {
            oam_touch(bus, self.sp, true);
          }
        }
        MicroOp::FetchCb => {
          oam_touch(bus, self.pc, false);
          let cb_op = bus.read(self.pc);
          self.pc = self.pc.wrapping_add(1);
          f.cb = Some(cb_op);
          f.ops = CB[usize::from(cb_op)];
          f.idx = 0;
        }
        MicroOp::ReadImm8(tmp) => {
          oam_touch(bus, self.pc, false);
          f.t[slot(tmp)] = bus.read(self.pc);
          self.pc = self.pc.wrapping_add(1);
        }
        MicroOp::Read8(a, tmp) => {
          let addr = self.resolve(a, f.t);
          if f.cb.is_none() && matches!(f.op, 0x2A | 0x3A) {
            oam_touch_idu(bus, addr);
          } else {
            oam_touch(bus, addr, false);
          }
          f.read = bus.read(addr);
          f.t[slot(tmp)] = f.read;
          self.advance_hl(a);
        }
        MicroOp::Write8(a, s) => {
          if matches!(s, Src8::Alu) && !f.committed {
            f.alu =
              self.commit(bus, instruction_of(f.op, f.cb, f.t), f.read, f.t);
            f.committed = true;
          }
          let value = self.source(s, f.t, f.alu);
          let addr = self.resolve(a, f.t);
          oam_touch(bus, addr, true);
          bus.write(addr, value);
          self.advance_hl(a);
        }
        MicroOp::PushHi(s) | MicroOp::PushLo(s) => {
          self.sp = self.sp.wrapping_sub(1);
          let value = self.source(s, f.t, f.alu);
          // Dispatch's low push keeps only the requests still flagged in IF.
          // That is read before the write, which may itself be to IF.
          if f.dispatching && matches!(micro, MicroOp::PushLo(_)) {
            f.queue &= bus.if_untraced();
          }
          oam_touch(bus, self.sp, true);
          bus.write(self.sp, value);
        }
        MicroOp::PopLo(tmp) | MicroOp::PopHi(tmp) => {
          // The first pop of POP, RET and RETI is the read-with-increment case.
          if matches!(micro, MicroOp::PopLo(_))
            && f.cb.is_none()
            && (f.op & 0xCF == 0xC1 || matches!(f.op, 0xC9 | 0xD9))
          {
            oam_touch_idu(bus, self.sp);
          } else {
            oam_touch(bus, self.sp, false);
          }
          f.t[slot(tmp)] = bus.read(self.sp);
          self.sp = self.sp.wrapping_add(1);
        }
        MicroOp::CondSkip { gate, skip } => {
          if !self.gate_holds(gate, bus) {
            f.idx += usize::from(skip);
          }
        }
        MicroOp::SetPc(p) => {
          self.pc = match p {
            PcSrc::Abs => u16::from_le_bytes(f.t),
            PcSrc::Rel(tmp) => {
              self.pc.wrapping_add_signed(i16::from(f.t[slot(tmp)] as i8))
            }
            PcSrc::HlPtr => self.hl(),
            PcSrc::Vector(v) => u16::from(v),
          };
        }
        MicroOp::SampleIrq => f.queue = bus.ie_untraced(),
        MicroOp::Dispatch => {
          self.ime = false;
          self.ime_pending = false;
          self.halt = false;
          let pending = f.queue & 0x1F;
          if pending == 0 {
            self.pc = 0;
          } else {
            let bit = pending.trailing_zeros();
            bus.acknowledge_interrupt(1 << bit);
            self.pc = 0x40 + 8 * bit as u16;
          }
        }
        MicroOp::StopEffect => {
          // A pending interrupt makes the padding byte the next opcode. The
          // CondSkip above left PC on that byte, so nothing else to undo.
          // A held button exits STOP at once: no DIV reset, no speed switch,
          // no idle (SameBoy `stop()`).
          if !bus.joypad_exits_stop() {
            bus.reset_div();
            let switched = bus.perform_speed_switch();
            // A pending interrupt means STOP does not stop.
            if !bus.irq_pending_untraced() {
              self.halt = true;
              // A speed switch holds the CPU in HALT for about $20008
              // T-cycles at the new speed (SameBoy `stop()`). With no switch,
              // the CPU idles until a button is pressed (Pan Docs "STOP").
              self.switch_halt = if switched {
                SPEED_SWITCH_HALT
              } else {
                STOP_WAIT
              };
            }
          }
        }
        MicroOp::Commit => {
          if !f.committed {
            f.alu =
              self.commit(bus, instruction_of(f.op, f.cb, f.t), f.read, f.t);
            f.committed = true;
          }
        }
      }
    }
  }

  /// What the next M-cycle starts with: the EI latch applies, a halted CPU
  /// idles until a request is pending, and a wake dispatches or resumes.
  fn start(&mut self, bus: &Bus) -> Start {
    if self.locked {
      return Start::Idle;
    }
    if self.ime_pending {
      self.ime = true;
      self.ime_pending = false;
    }
    if self.halt {
      if self.switch_halt == STOP_WAIT {
        // Only a button wakes a STOP: a line going low is the joypad
        // interrupt's falling edge. Other interrupts leave it idle.
        if !bus.joypad_exits_stop() {
          return Start::Idle;
        }
        self.switch_halt = 0;
        self.halt = false;
        return Start::Wake;
      }
      if !bus.irq_pending_untraced() {
        if self.switch_halt > 0 {
          self.switch_halt -= 1;
          if self.switch_halt == 0 {
            self.halt = false;
          }
        }
        return Start::Idle;
      }
      self.switch_halt = 0;
      self.halt = false;
      return Start::Wake;
    }
    Start::Fetch
  }

  /// M1: the opcode fetch. The halt bug leaves PC on the byte, so the byte is
  /// read again as the instruction's first operand (Pan Docs "HALT").
  fn fetch(&mut self, bus: &mut Bus) -> InFlight {
    bus.set_m_cycle(1);
    oam_touch(bus, self.pc, false);
    let op = bus.read(self.pc);
    if self.halt_bug {
      self.halt_bug = false;
    } else {
      self.pc = self.pc.wrapping_add(1);
    }
    // Magic breakpoint: `ld b,b` is a no-op real code never emits (as in `tick`).
    if op == 0x40 {
      self.magic += 1;
    }
    InFlight {
      op,
      cb: None,
      ops: BASE[usize::from(op)],
      idx: 1,
      m: 1,
      t: [0; 2],
      read: 0,
      committed: false,
      alu: None,
      queue: 0,
      dispatching: false,
    }
  }

  /// The address a micro-op reads or writes.
  fn resolve(&self, a: Addr, t: [u8; 2]) -> u16 {
    match a {
      Addr::Pc => self.pc,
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
      Instruction::Nop => {}
      Instruction::Undefined(_) => self.locked = true,
      Instruction::Halt => {
        if bus.irq_pending_untraced() {
          if self.ime {
            // Dispatch follows at once, and it pushes HALT itself, so the
            // handler returns to HALT (SameBoy `halt()`; the EI-then-HALT case).
            self.pc = self.pc.wrapping_sub(1);
          } else {
            self.halt_bug = true;
          }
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
