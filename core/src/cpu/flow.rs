use super::{Bus, CPU};

impl CPU {
  pub(super) fn jump(&mut self, addr: u16) {
    self.pc = addr;
  }

  pub(super) fn call(&mut self, bus: &mut Bus, addr: u16) {
    self.push16(bus, self.pc);
    self.pc = addr;
  }

  pub(super) fn ret(&mut self, bus: &mut Bus) {
    self.pc = self.pop16(bus);
  }

  pub(super) fn jr(&mut self, n: i8) {
    // PC-relative jump with a signed offset, wrapping the 16-bit space.
    self.pc = self.pc.wrapping_add_signed(i16::from(n));
  }

  pub(super) fn rst(&mut self, bus: &mut Bus, vector: u16) {
    self.push16(bus, self.pc);
    self.pc = vector;
  }
}
