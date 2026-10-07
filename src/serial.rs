use std::debug_assert_matches;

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

  pub fn write(&mut self, address: u16, mut value: u8) {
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
        // "poll until transfer done" loop then terminates.
        if value & 0x80 != 0 {
          self.output.push(self.sb);
          value &= !0x80;
        }
        self.sc = value;
      }
      _ => {}
    }
  }

  pub fn take_output(&mut self) -> Vec<u8> {
    std::mem::take(&mut self.output)
  }
}
