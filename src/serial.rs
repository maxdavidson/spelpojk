use crate::interrupts::Interrupts;
use std::debug_assert_matches;

#[cfg(test)]
mod tests {
  use super::*;

  /// Drain-into appends to (and reuses) the caller's buffer.
  #[test]
  fn drain_into_reuses_caller_buffer() {
    let mut mem = crate::mem::Memory::new();
    let mut s = Serial::new();
    s.write(0xFF01, 0x42, &mut mem);
    s.write(0xFF02, 0x81, &mut mem); // start transfer: captures SB
    let mut buf = Vec::with_capacity(16);
    s.take_output_into(&mut buf);
    assert_eq!(buf, [0x42]);
    s.write(0xFF01, 0x07, &mut mem);
    s.write(0xFF02, 0x81, &mut mem);
    s.take_output_into(&mut buf);
    assert_eq!(buf, [0x42, 0x07]);
    assert_eq!(buf.capacity(), 16, "repeat drains must not reallocate");
  }

  /// A completed transfer raises the serial interrupt: ROMs that wait on
  /// it instead of polling SC bit 7 would otherwise hang.
  #[test]
  fn transfer_completion_raises_serial_interrupt() {
    let mut mem = crate::mem::Memory::new();
    let mut s = Serial::new();
    assert_eq!(mem.interrupt_flags() & 0x08, 0, "no interrupt yet");
    s.write(0xFF01, 0x42, &mut mem);
    s.write(0xFF02, 0x81, &mut mem); // start transfer
    assert_eq!(
      mem.interrupt_flags() & 0x08,
      0x08,
      "serial interrupt must be raised on completion"
    );
    // Writing SC without the start bit must not raise it again.
    mem.clear_interrupts();
    s.write(0xFF02, 0x01, &mut mem);
    assert_eq!(
      mem.interrupt_flags() & 0x08,
      0,
      "only bit 7 starts a transfer"
    );
  }
}

/// Game Boy serial link: SB ($FF01) and SC ($FF02), plus the captured
/// output bytes used for test-ROM reporting.
pub(crate) struct Serial {
  sb: u8,
  sc: u8,
  output: Vec<u8>,
}

impl Serial {
  pub fn new() -> Self {
    Self {
      sb: 0,
      sc: 0,
      output: Vec::new(),
    }
  }

  pub fn read(&self, address: u16) -> u8 {
    debug_assert_matches!(
      address,
      0xFF01..=0xFF02,
      "serial read out of range: {address:#06X}"
    );
    match address {
      0xFF01 => self.sb,
      0xFF02 => self.sc,
      _ => 0xFF,
    }
  }

  pub fn write(
    &mut self,
    address: u16,
    mut value: u8,
    mem: &mut crate::mem::Memory,
  ) {
    debug_assert_matches!(
      address,
      0xFF01..=0xFF02,
      "serial write out of range: {address:#06X}"
    );
    match address {
      // Serial data (SB): holds the outgoing byte before SC starts
      // a transfer.
      0xFF01 => {
        self.sb = value;
      }
      0xFF02 => {
        // Serial control (SC): writing bit 7 starts a transfer of the
        // byte in SB ($FF01). The transfer completes instantly here,
        // so capture the byte and clear bit 7 at once — the ROM's
        // "poll until transfer done" loop then terminates. The
        // completion interrupt is raised too: ROMs that wait on it
        // (Blargg's shell does) would otherwise hang forever.
        if value & 0x80 != 0 {
          self.output.push(self.sb);
          value &= !0x80;
          mem.request_interrupt(Interrupts::SERIAL);
        }
        self.sc = value;
      }
      _ => {}
    }
  }

  pub fn take_output(&mut self) -> Vec<u8> {
    std::mem::take(&mut self.output)
  }

  /// Append pending output bytes into a caller-owned buffer, reusing
  /// its capacity across polls (no per-call allocation for repeat
  /// callers that keep their buffer alive).
  pub fn take_output_into(&mut self, out: &mut Vec<u8>) {
    out.extend_from_slice(&self.output);
    self.output.clear();
  }
}
