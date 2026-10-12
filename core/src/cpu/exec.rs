use super::{CPU, Bus, Instruction, MCycles, Flags, Reg8, RotDir, CbOp};

impl CPU {
  // One arm per instruction. Kept as one table: the micro-op rewrite replaces it.
  #[allow(clippy::too_many_lines)]
  pub(super) fn exec(&mut self, bus: &mut Bus, instr: Instruction) -> MCycles {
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
      // STOP: modelled here is only the CGB speed-switch handshake. STOP
      // leaves IME alone (SameBoy's `stop()` never writes it, and Pan Docs
      // lists no STOP effect on IME). Not modelled: DMG's DIV
      // reset (Pan Docs "$FF04 — DIV": DIV "is reset when executing the
      // `stop` instruction"), and the instruction's two-byte length
      // (Pan Docs "Reducing Power Consumption" "Using the STOP
      // instruction": "STOP is normally a 2-byte instruction where the
      // second byte is ignored", so `Instruction::Stop` being 1 byte here
      // is a simplification). Nor is stopping the CPU modelled, which on
      // DMG is what the instruction actually does.
      Instruction::Stop => {
        // Hardware STOP reads a padding byte after the opcode, and the
        // CPU consumes it, unless an interrupt is already pending when
        // STOP starts. Then the byte is executed as the next opcode
        // (SameBoy `stop()`: "When entering with IF&IE, the 2nd byte of
        // STOP is actually executed"). The fetch advanced PC past both
        // bytes, so step it back one to re-run the second.
        let pending = bus.read(0xFFFF) & bus.read(0xFF0F) & 0x1F != 0;
        if pending {
          self.pc = self.pc.wrapping_sub(1);
        }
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
      // per-rotate; the opcode flag table pins it too.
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
}
