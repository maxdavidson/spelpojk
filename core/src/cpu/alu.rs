use super::{CPU, Flags, Alu, RotDir};

impl CPU {
  pub(super) fn alu_add(&mut self, v: u8) {
    let a = self.a;
    let (sum, carry) = a.overflowing_add(v);
    self.a = sum;
    self.f.set(Flags::Z, self.a == 0);
    self.f.remove(Flags::N);
    self.f.set(Flags::H, (a & 0x0F) + (v & 0x0F) > 0x0F);
    self.f.set(Flags::C, carry);
  }

  pub(super) fn alu_adc(&mut self, v: u8) {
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

  pub(super) fn alu_sub(&mut self, v: u8) {
    let a = self.a;
    self.a = a.wrapping_sub(v);
    self.f.set(Flags::Z, self.a == 0);
    self.f.insert(Flags::N);
    self.f.set(Flags::H, (a & 0x0F) < (v & 0x0F));
    self.f.set(Flags::C, a < v);
  }

  pub(super) fn alu_sbc(&mut self, v: u8) {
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

  pub(super) fn alu_and(&mut self, v: u8) {
    self.a &= v;
    self.f.set(Flags::Z, self.a == 0);
    self.f.remove(Flags::N);
    self.f.insert(Flags::H);
    self.f.remove(Flags::C);
  }

  pub(super) fn alu_or(&mut self, v: u8) {
    self.a |= v;
    self.f.set(Flags::Z, self.a == 0);
    self.f.remove(Flags::N | Flags::H | Flags::C);
  }

  pub(super) fn alu_xor(&mut self, v: u8) {
    self.a ^= v;
    self.f.set(Flags::Z, self.a == 0);
    self.f.remove(Flags::N | Flags::H | Flags::C);
  }

  /// CP: compare A with v, set flags only.
  pub(super) fn alu_cp(&mut self, v: u8) {
    let a = self.a;
    self.f.set(Flags::Z, a == v);
    self.f.insert(Flags::N);
    self.f.set(Flags::H, (a & 0x0F) < (v & 0x0F));
    self.f.set(Flags::C, a < v);
  }

  /// Apply an ALU operation to A.
  pub(super) fn alu(&mut self, al: Alu, v: u8) {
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

  /// A-rotate flags: Z/N/H cleared and C from the shifted-out bit. This
  /// is the *legacy* rotate contract, and it is deliberately not the one
  /// [`CPU::rot_cb`] implements (Pan Docs "CPU instruction set",
  /// RLCA/RRCA/RLA/RRA rows: flags "0 0 0 C").
  pub(super) fn rot_a(&mut self, v: u8, dir: RotDir, carry_in: u8) -> u8 {
    let (result, carry) = Self::barrel(v, dir, carry_in);
    self.f.remove(Flags::Z | Flags::N | Flags::H);
    self.f.set(Flags::C, carry != 0);
    result
  }

  /// CB shift flags: Z from the result, N/H cleared, C from the
  /// shifted-out bit.
  pub(super) fn rot_cb(&mut self, v: u8, dir: RotDir, carry_in: u8) -> u8 {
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
  pub(super) fn test_bit(&mut self, v: u8, index: u8) {
    let mask = 1 << index;
    self.f.set(Flags::Z, (v & mask) == 0);
    self.f.remove(Flags::N);
    // H is always set by BIT on the Game Boy.
    self.f.insert(Flags::H);
    // C is untouched.
  }

  /// DAA: decimal adjust A — the most-reimplemented-wrong instruction on
  /// the platform. It converts A into packed BCD after an `add`/`adc` or
  /// a `sub`/`sbc`, and the two directions are *asymmetric*: on add the
  /// corrections add and may set C, on subtract they subtract and C
  /// passes through untouched. Pan Docs "CPU instruction set" gives its
  /// flags as "Z - 0 C": Z from the final A, H always cleared, C
  /// per the tables below.
  pub(super) fn daa(&mut self) {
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
  pub(super) fn add_sp(&mut self, offset: i8) {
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
  pub(super) fn add_sp_flags(&mut self, base: u16, offset: i8) {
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
  pub(super) fn add_hl(&mut self, v: u16) {
    let hl = self.hl();
    self.set_hl(hl.wrapping_add(v));
    // Z is not affected by 16-bit ADD. This is *not* a DMG quirk and
    // there is no DMG/CGB split: Pan Docs "CPU instruction set" lists Z
    // as "-" for ADD HL,r16 on both models, and the flag row in
    // the opcode table agrees. (The old note about "reference logs"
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
}
