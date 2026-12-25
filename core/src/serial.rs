use crate::interrupts::Interrupts;
use std::debug_assert_matches;

impl Serial {
  /// Snapshot the serial registers, any transfer in flight, and the pending
  /// output queue.
  pub(crate) fn snapshot(&self) -> SerialSaveState {
    SerialSaveState {
      sb: self.sb,
      sc: self.sc,
      output: self.output.clone(),
      outgoing: self.outgoing,
      remaining: self.remaining,
    }
  }

  /// Restore the serial state. The output queue is copied into the one the
  /// engine has, so it keeps its capacity, and only its newest bytes up to the
  /// cap are kept.
  pub(crate) fn restore(&mut self, state: &SerialSaveState) {
    self.sb = state.sb;
    self.sc = state.sc;
    self.output.clear();
    let skip = state.output.len().saturating_sub(MAX_OUTPUT);
    self.output.extend_from_slice(&state.output[skip..]);
    self.outgoing = state.outgoing;
    self.remaining = state.remaining;
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::time::TCycles;

  /// A counter value just after a serial clock edge, so a transfer started
  /// there takes exactly `TRANSFER_T_CYCLES`.
  const EDGE: u16 = 0u16.wrapping_sub(2);

  fn at(t: u32) -> u16 {
    EDGE.wrapping_add(t as u16)
  }

  /// Run the whole transfer in one step.
  fn finish(s: &mut Serial, mem: &mut crate::memory::Memory) {
    s.tick(TCycles(TRANSFER_T_CYCLES), EDGE, mem);
  }

  /// A transfer in flight survives a snapshot: the restored serial finishes
  /// it on the same T-cycle as the original, and raises the same interrupt.
  #[test]
  fn an_in_flight_transfer_survives_a_snapshot() {
    let mut mem = crate::memory::Memory::new();
    let mut s = Serial::new_in_mode(crate::SystemMode::Dmg);
    s.write(0xFF01, 0x5A, &mut mem);
    s.write(0xFF02, 0x81, &mut mem);
    s.tick(TCycles(1000), EDGE, &mut mem);
    let mut restored = Serial::new_in_mode(crate::SystemMode::Dmg);
    restored.restore(&s.snapshot());
    restored.tick(TCycles(TRANSFER_T_CYCLES - 1001), at(1000), &mut mem);
    assert_eq!(mem.interrupt_flags() & 0x08, 0, "one T-cycle still to go");
    restored.tick(TCycles(1), at(TRANSFER_T_CYCLES - 1), &mut mem);
    assert_eq!(mem.interrupt_flags() & 0x08, 0x08);
    let mut out = Vec::new();
    restored.take_output_into(&mut out);
    assert_eq!(out, [0x5A]);
  }

  #[test]
  fn power_up_sc_has_unused_bits_set() {
    assert_eq!(
      Serial::new_in_mode(crate::SystemMode::Dmg).read(0xFF02),
      0x7E
    );
    assert_eq!(
      Serial::new_in_mode(crate::SystemMode::Cgb).read(0xFF02),
      0x7F
    );
  }

  /// SC read-back: unused bits 6-2 read 1 (`SameBoy` stores
  /// `value | (~0x83)`); on `DMG` the nonexistent fast-clock bit 1
  /// reads 1 as well.
  #[test]
  fn sc_readback_masks_unused_bits() {
    let mut mem = crate::memory::Memory::new(); // DMG
    let mut s = Serial::new_in_mode(crate::SystemMode::Dmg);
    s.write(0xFF02, 0x00, &mut mem);
    assert_eq!(s.read(0xFF02), 0x7E);
    // Bit 7 reads set while the transfer is in flight, then clears.
    s.write(0xFF02, 0x81, &mut mem);
    assert_eq!(s.read(0xFF02), 0xFF);
    finish(&mut s, &mut mem);
    assert_eq!(s.read(0xFF02), 0x7F);
    let mut cgb = crate::memory::Memory::new_in_mode(crate::SystemMode::Cgb);
    let mut s2 = Serial::new_in_mode(crate::SystemMode::Dmg);
    s2.write(0xFF02, 0x00, &mut cgb);
    assert_eq!(s2.read(0xFF02), 0x7C);
    s2.write(0xFF02, 0x03, &mut cgb);
    assert_eq!(s2.read(0xFF02), 0x7F);
  }

  /// An external-clock transfer (SC bit 0 clear) never completes without a
  /// partner: bit 7 stays set, SB keeps its byte, and no IRQ is raised.
  /// Writing SC without bit 7 cancels it.
  #[test]
  fn external_clock_transfer_stays_pending() {
    let mut mem = crate::memory::Memory::new();
    let mut s = Serial::new_in_mode(crate::SystemMode::Dmg);
    s.write(0xFF01, 0x55, &mut mem);
    s.write(0xFF02, 0x80, &mut mem);
    s.tick(TCycles(10 * TRANSFER_T_CYCLES), EDGE, &mut mem);
    assert_eq!(s.read(0xFF02) & 0x80, 0x80, "still pending");
    assert_eq!(s.read(0xFF01), 0x55, "SB untouched");
    assert_eq!(mem.interrupt_flags() & 0x08, 0, "no serial IRQ");
    s.write(0xFF02, 0x00, &mut mem);
    assert_eq!(s.read(0xFF02) & 0x80, 0, "cancelled");
  }

  /// Drain-into appends to (and reuses) the caller's buffer.
  #[test]
  fn drain_into_reuses_caller_buffer() {
    let mut mem = crate::memory::Memory::new();
    let mut s = Serial::new_in_mode(crate::SystemMode::Dmg);
    s.write(0xFF01, 0x42, &mut mem);
    s.write(0xFF02, 0x81, &mut mem); // start transfer: captures SB
    finish(&mut s, &mut mem);
    let mut buf = Vec::with_capacity(16);
    s.take_output_into(&mut buf);
    assert_eq!(buf, [0x42]);
    s.write(0xFF01, 0x07, &mut mem);
    s.write(0xFF02, 0x81, &mut mem);
    finish(&mut s, &mut mem);
    s.take_output_into(&mut buf);
    assert_eq!(buf, [0x42, 0x07]);
    assert_eq!(buf.capacity(), 16, "repeat drains must not reallocate");
  }

  /// The serial interrupt is raised when the transfer completes, not when
  /// SC is written: a handler that runs early reads state the ROM has not
  /// set yet, and Tetris's menu depends on that ordering.
  #[test]
  fn transfer_completion_raises_serial_interrupt() {
    let mut mem = crate::memory::Memory::new();
    let mut s = Serial::new_in_mode(crate::SystemMode::Dmg);
    assert_eq!(mem.interrupt_flags() & 0x08, 0, "no interrupt yet");
    s.write(0xFF01, 0x42, &mut mem);
    s.write(0xFF02, 0x81, &mut mem); // start transfer
    assert_eq!(
      mem.interrupt_flags() & 0x08,
      0,
      "no interrupt while the transfer is in flight"
    );
    s.tick(TCycles(TRANSFER_T_CYCLES - 1), EDGE, &mut mem);
    assert_eq!(mem.interrupt_flags() & 0x08, 0, "one cycle short");
    s.tick(TCycles(1), at(TRANSFER_T_CYCLES - 1), &mut mem);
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

  /// With no cable attached, a master's SB reads $FF once the transfer
  /// completes (Pan Docs: "a master will start to receive $FF bytes"). The
  /// outgoing byte is still captured for test-ROM output.
  #[test]
  fn sb_receives_ff_with_no_partner() {
    let mut mem = crate::memory::Memory::new();
    let mut s = Serial::new_in_mode(crate::SystemMode::Dmg);
    s.write(0xFF01, 0x55, &mut mem);
    s.write(0xFF02, 0x81, &mut mem);
    finish(&mut s, &mut mem);
    assert_eq!(s.read(0xFF01), 0xFF);
    let mut buf = Vec::new();
    s.take_output_into(&mut buf);
    assert_eq!(buf, [0x55]);
  }

  /// Undrained output stops growing at the cap, keeps its newest bytes and
  /// never reallocates.
  #[test]
  #[allow(clippy::cast_possible_truncation)] // Bytes wrap on purpose.
  fn undrained_output_is_capped() {
    let mut mem = crate::memory::Memory::new();
    let mut s = Serial::new_in_mode(crate::SystemMode::Dmg);
    let capacity = s.output.capacity();
    for i in 0..3 * MAX_OUTPUT {
      s.write(0xFF01, i as u8, &mut mem);
      s.write(0xFF02, 0x81, &mut mem);
      finish(&mut s, &mut mem);
    }
    assert!(s.output.len() <= MAX_OUTPUT);
    assert_eq!(s.output.capacity(), capacity);
    assert_eq!(s.output.last(), Some(&((3 * MAX_OUTPUT - 1) as u8)));
  }
}

/// Game Boy serial link: SB ($FF01) and SC ($FF02), plus the captured
/// output bytes used for test-ROM reporting.
pub(crate) struct Serial {
  sb: u8,
  sc: u8,
  output: Vec<u8>,
  /// Byte being sent by the transfer in flight.
  outgoing: u8,
  /// Bits the in-flight transfer still has to shift; 0 when idle.
  remaining: u32,
}

/// Ceiling on captured output no host has drained. Test ROMs, its only
/// readers, drain it often; a game sending a byte a frame to no reader would
/// otherwise grow it, and every save state with it, without bound.
const MAX_OUTPUT: usize = 4096;

/// One transfer from counter zero: 8 bits at the 8192 Hz internal clock,
/// 1 ms or 4096 T-cycles at normal speed (Pan Docs, "Serial Data Transfer
/// (Link Cable)").
#[cfg(test)]
const TRANSFER_T_CYCLES: u32 = 4096;

impl Serial {
  /// Serial as the boot ROM leaves it: SC is $7E on DMG and $7F on CGB
  /// (Pan Docs "Power Up Sequence"), so the unused bits read 1 from power-on.
  pub fn new_in_mode(mode: crate::SystemMode) -> Self {
    let sc = match mode {
      crate::SystemMode::Dmg => 0x7E,
      crate::SystemMode::Cgb => 0x7F,
    };
    Self {
      sb: 0,
      sc,
      output: Vec::with_capacity(MAX_OUTPUT),
      outgoing: 0,
      remaining: 0,
    }
  }

  /// Advance an in-flight transfer by `cycles` CPU T-cycles, from the
  /// system counter (DIV's internal counter) at `counter`. The internal clock
  /// is divided from that counter, so a bit shifts on each falling edge of
  /// its bit 8 (bit 3 with the CGB fast clock), aligned to reset rather than
  /// to the SC write (Mooneye serial/boot_sclk_align-dmgABCmgb). On
  /// completion the outgoing byte is queued for test-ROM output, SB reads
  /// $FF (no partner, Pan Docs: "a master will start to receive $FF bytes"),
  /// SC bit 7 clears, and the serial interrupt is requested.
  pub(crate) fn tick(
    &mut self,
    cycles: crate::time::TCycles,
    counter: u16,
    mem: &mut crate::memory::Memory,
  ) {
    if self.remaining == 0 {
      return;
    }
    let shift = if mem.cgb() && self.sc & 0x02 != 0 {
      4
    } else {
      9
    };
    // The edges land 2 T before the counter's own bit 8 falls (fitted:
    // Mooneye boot_sclk_align-dmgABCmgb with boot_div, and Gambatte serial).
    let start = u32::from(counter) + 2;
    let edges =
      (((start + cycles.0) >> shift) - (start >> shift)).min(self.remaining);
    // Each edge shifts SB left, taking in a 1 from the line (no partner).
    for _ in 0..edges {
      self.sb = self.sb << 1 | 1;
    }
    self.remaining -= edges;
    if self.remaining == 0 {
      if self.output.len() == MAX_OUTPUT {
        // Drop the older half rather than one byte, so a full queue is not
        // shifted on every byte.
        self.output.drain(..MAX_OUTPUT / 2);
      }
      self.output.push(self.outgoing);
      self.sc &= !0x80;
      mem.request_interrupt(Interrupts::SERIAL);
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
    value: u8,
    mem: &mut crate::memory::Memory,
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
        // Serial control (SC): writing bit 7 starts a transfer of the byte
        // in SB ($FF01). The transfer runs for eight serial clocks and is
        // completed by `tick`, which raises the serial interrupt. Raising
        // it here, before the transfer could finish, sends ROMs down the
        // wrong path (Tetris's menu reads its link-state flag in the
        // handler and skips the input test).
        //
        // Bit 0 selects the shift clock. With the external clock (bit 0
        // clear) nothing clocks the transfer on a machine with no partner,
        // so it stays pending: bit 7 stays set, SB keeps its byte, and no
        // IRQ fires. Tetris writes $80 here before its menu reads the
        // buttons, and completing that transfer sends it down the wrong path.
        //
        // SIMPLIFICATION — no shifting and no peer: with the internal clock
        // the byte in SB is the whole payload, and the received byte is $FF
        // (see `tick`).
        if value & 0x81 == 0x81 && self.remaining == 0 {
          self.outgoing = self.sb;
          self.remaining = 8;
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
        if self.remaining > 0 || value & 0x81 == 0x80 {
          self.sc |= 0x80;
        }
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
  sb: u8,
  sc: u8,
  output: Vec<u8>,
  outgoing: u8,
  remaining: u32,
}
