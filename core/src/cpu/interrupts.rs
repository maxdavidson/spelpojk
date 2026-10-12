use super::{CPU, Bus, Interrupts};

impl CPU {
  /// Any of the five interrupt lines pending? Only bits 0-4 are
  /// hardware lines, so the check masks to them: IF's upper bits read
  /// 1 (Pan Docs "Interrupt Flags") and IE stores written high bits
  /// (Mooneye acceptance/bits/unused_hwio-GS writes $E0 to IE and
  /// expects it back), so a raw `IE & IF` byte can be nonzero with no
  /// line raised. All three call sites (HALT wake, post-instruction
  /// service, HALT-bug arm) must use this, never the raw AND.
  pub(super) fn irq_pending(bus: &Bus) -> bool {
    bus.read(0xFF0F) & bus.read(0xFFFF) & 0x1F != 0
  }

  pub(super) fn service_interrupt(&mut self, bus: &mut Bus) {
    let iflag = bus.read(0xFF0F);
    let ie = bus.read(0xFFFF);
    let pending = Interrupts::from_bits_truncate(iflag & ie);
    if pending.is_empty() {
      return;
    }
    // Lowest set bit wins; anything outside the five flags falls
    // through to the joypad vector. The joypad vector is $60, the same
    // slot as the RST/$60 vector and the Joypad handler every GB ROM
    // places there (Pan Docs "Interrupt Sources": VBlank $40,
    // LCD STAT $48, Timer $50, Serial $58, Joypad $60).
    let (flag, vector) = Interrupts::VECTORS
      .iter()
      .find(|(flag, _)| pending.contains(*flag))
      .map_or((Interrupts::JOYPAD, 0x60), |&(flag, vector)| (flag, vector));
    bus.write(0xFF0F, iflag & !flag.bits());
    // Dispatch leaves HALT: a HALT that dispatched at once (EI; HALT with
    // the interrupt pending) would otherwise stay latched with nothing
    // left to wake it.
    self.halt = false;
    self.ime = false;
    self.ime_pending = false;
    let pc = self.pc;
    self.push16(bus, pc);
    self.pc = vector;
  }
}
