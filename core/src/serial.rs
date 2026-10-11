use crate::interrupts::Interrupts;
use std::debug_assert_matches;

impl Serial {
  /// Snapshot the serial registers and the pending output queue.
  pub(crate) fn snapshot(&self) -> crate::save_state::SerialSaveState {
    crate::save_state::SerialSaveState {
      sb: self.sb,
      sc: self.sc,
      output: self.output.clone(),
    }
  }

  /// Restore the serial registers and output queue. Takes the state by value
  /// so the output queue moves into the engine rather than being copied.
  pub(crate) fn restore(&mut self, state: crate::save_state::SerialSaveState) {
    self.sb = state.sb;
    self.sc = state.sc;
    self.output = state.output;
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  /// SC read-back: unused bits 6-2 read 1 (SameBoy stores
  /// `value | (~0x83)`); on `DMG` the nonexistent fast-clock bit 1
  /// reads 1 as well.
  #[test]
  fn sc_readback_masks_unused_bits() {
    let mut mem = crate::mem::Memory::new(); // DMG
    let mut s = Serial::new();
    s.write(0xFF02, 0x00, &mut mem);
    assert_eq!(s.read(0xFF02), 0x7E);
    // A transfer clears bit 7 instantly; stored bits survive.
    s.write(0xFF02, 0x81, &mut mem);
    assert_eq!(s.read(0xFF02), 0x7F);
    let mut cgb = crate::mem::Memory::new_in_mode(crate::SystemMode::Cgb);
    let mut s2 = Serial::new();
    s2.write(0xFF02, 0x00, &mut cgb);
    assert_eq!(s2.read(0xFF02), 0x7C);
    s2.write(0xFF02, 0x03, &mut cgb);
    assert_eq!(s2.read(0xFF02), 0x7F);
  }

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
        //
        // SIMPLIFICATION — Pan Docs "Serial Data Transfer (Link
        // Cable)": a real transfer runs eight clock cycles, about 1 ms
        // (4096 T-cycles at the 8192 Hz internal clock), with SC bit 7
        // held high while SB shifts a bit out and a bit in per clock.
        // This model drops all of that: there is no duration (the whole
        // transfer is this one write), no shifting, and no received
        // byte — nothing ever arrives in SB, so SB keeps reading back
        // the byte that went out, never what a peer sent.
        if value & 0x80 != 0 {
          self.output.push(self.sb);
          value &= !0x80;
          mem.request_interrupt(Interrupts::SERIAL);
        }
        // SC bits 6-2 are unused and read 1: SameBoy stores
        // `value | (~0x83)` on an SC write, and Pan Docs $FF02 marks
        // those cells blank. SameBoy also forces bit 1 on non-CGB
        // (`value |= 2`), where the fast-clock bit does not exist —
        // reads high like other unconnected bits. Bits 1-0 are stored
        // but change no behaviour here: the model only ever assumes
        // the internal clock, and no peer supplies an external one.
        let unused = 0x7C | u8::from(!mem.cgb()) << 1;
        self.sc = value | unused;
      }
      _ => {}
    }
  }

  pub fn take_output_into(&mut self, out: &mut Vec<u8>) {
    out.extend_from_slice(&self.output);
    self.output.clear();
  }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct SerialSaveState {
  pub sb: u8,
  pub sc: u8,
  pub output: Vec<u8>,
}
