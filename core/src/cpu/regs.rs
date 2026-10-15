#[cfg(test)]
use super::Bus;
use super::{CPU, Flags, Reg8, Reg16};

impl CPU {
  /// 16-bit pair views. Byte order is explicit, not host-dependent:
  /// `from_be_bytes([hi, lo])` matches the `[B, C]` field order (B is
  /// always the high byte by Game Boy convention). The `_le` form with
  /// swapped elements would be equivalent; mixing them up swaps the
  /// pair, so every site below uses this same `[hi, lo]` order.
  pub(super) fn bc(&self) -> u16 {
    u16::from_be_bytes([self.b, self.c])
  }

  pub(super) fn de(&self) -> u16 {
    u16::from_be_bytes([self.d, self.e])
  }

  pub(super) fn hl(&self) -> u16 {
    u16::from_be_bytes([self.h, self.l])
  }

  pub(super) fn set_bc(&mut self, v: u16) {
    [self.b, self.c] = v.to_be_bytes();
  }

  pub(super) fn set_de(&mut self, v: u16) {
    [self.d, self.e] = v.to_be_bytes();
  }

  pub(super) fn set_hl(&mut self, v: u16) {
    [self.h, self.l] = v.to_be_bytes();
  }

  /// Read an 8-bit register slot. `Hl` is the memory byte at address HL —
  /// it occupies register slot 6 in the opcode encoding, sharing the value
  /// space of the true registers.
  #[cfg(test)]
  pub(super) fn get_r8(&self, bus: &Bus, r: Reg8) -> u8 {
    match r {
      Reg8::HL => bus.read(self.hl()),
      other => self.read_reg(other),
    }
  }

  /// Write an 8-bit register slot; `Hl` writes through to memory at HL.
  #[cfg(test)]
  pub(super) fn set_r8(&mut self, bus: &mut Bus, r: Reg8, v: u8) {
    match r {
      Reg8::HL => bus.write(self.hl(), v),
      other => self.write_reg(other, v),
    }
  }

  pub(super) fn read_reg(&self, r: Reg8) -> u8 {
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

  pub(super) fn write_reg(&mut self, r: Reg8, v: u8) {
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

  pub(super) fn get_r16(&self, r: Reg16) -> u16 {
    match r {
      Reg16::BC => self.bc(),
      Reg16::DE => self.de(),
      Reg16::HL => self.hl(),
      Reg16::SP => self.sp,
      Reg16::AF => u16::from_be_bytes([self.a, self.f.bits()]),
    }
  }

  pub(super) fn set_r16(&mut self, r: Reg16, v: u16) {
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

  #[cfg(test)]
  pub(super) fn push16(&mut self, bus: &mut Bus, val: u16) {
    let [hi, lo] = val.to_be_bytes();
    self.sp = self.sp.wrapping_sub(1);
    bus.write(self.sp, hi);
    self.sp = self.sp.wrapping_sub(1);
    bus.write(self.sp, lo);
  }

  #[cfg(test)]
  pub(super) fn pop16(&mut self, bus: &mut Bus) -> u16 {
    let lo = bus.read(self.sp);
    self.sp = self.sp.wrapping_add(1);
    let hi = bus.read(self.sp);
    self.sp = self.sp.wrapping_add(1);
    u16::from_be_bytes([hi, lo])
  }
}
