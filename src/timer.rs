use crate::interrupts::Interrupts;
use crate::time::TCycles;
use std::debug_assert_matches;

/// Game Boy timer: DIV, TIMA, TMA, TAC.
///
/// DIV ($FF04) ticks at 16384 Hz (every 256 T-cycles); any write resets it
/// to zero. TIMA ($FF05) ticks at the TAC-selected rate while TAC bit 2
/// is set; on overflow ($FF -> 00) it reloads from TMA ($FF06) and raises
/// the timer interrupt (IF bit 2).
///
/// `cycles` is in T-cycles (4.194304 MHz master clocks):
///   TAC 00: 4096 Hz   (every 1024 T)
///   TAC 01: 262144 Hz (every 16 T)
///   TAC 10: 65536 Hz  (every 64 T)
///   TAC 11: 16384 Hz  (every 256 T)
pub(crate) struct Timer {
  div: u8,
  tima: u8,
  tma: u8,
  tac: u8,
  /// Fractional cycle count toward the next DIV increment.
  div_cycles: u32,
  /// Fractional cycle count toward the next TIMA increment.
  tima_cycles: u32,
}

impl Timer {
  pub fn new() -> Self {
    Self {
      div: 0,
      tima: 0,
      tma: 0,
      tac: 0,
      div_cycles: 0,
      tima_cycles: 0,
    }
  }

  pub fn read(&self, address: u16) -> u8 {
    debug_assert_matches!(
      address,
      0xFF04..=0xFF07,
      "timer read out of range: {address:#06X}"
    );

    match address {
      0xFF04 => self.div,
      0xFF05 => self.tima,
      0xFF06 => self.tma,
      0xFF07 => self.tac,
      _ => 0xFF,
    }
  }

  pub fn write(&mut self, address: u16, value: u8) {
    debug_assert_matches!(
      address,
      0xFF04..=0xFF07,
      "timer write out of range: {address:#06X}"
    );

    match address {
      // DIV: any write resets it (and its fractional counter).
      0xFF04 => {
        self.div = 0;
        self.div_cycles = 0;
      }
      0xFF05 => {
        self.tima = value;
      }
      0xFF06 => {
        self.tma = value;
      }
      0xFF07 => {
        self.tac = value;
      }
      _ => {}
    }
  }

  pub fn tick(&mut self, cycles: TCycles, mem: &mut crate::mem::Memory) {
    let cycles = cycles.0;
    // DIV always advances.
    self.div_cycles += cycles;
    while self.div_cycles >= 256 {
      self.div_cycles -= 256;
      self.div = self.div.wrapping_add(1);
    }

    // TIMA advances only while enabled (TAC bit 2).
    if self.tac & 0x04 == 0 {
      self.tima_cycles = 0;
      return;
    }
    let interval = match self.tac & 0x03 {
      0 => 1024,
      1 => 16,
      2 => 64,
      _ => 256,
    };

    self.tima_cycles += cycles;
    while self.tima_cycles >= interval {
      self.tima_cycles -= interval;
      if self.tima == 0xFF {
        self.tima = self.tma; // reload TMA
        mem.request_interrupt(Interrupts::TIMER);
      } else {
        self.tima += 1;
      }
    }
  }
}
