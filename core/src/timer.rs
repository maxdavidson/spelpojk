use crate::SystemMode;
use crate::interrupts::Interrupts;
use crate::memory::Memory;
use crate::time::TCycles;
use std::debug_assert_matches;

/// Game Boy timer: DIV, TIMA, TMA, TAC.
///
/// The timer is a 16-bit counter of CPU-clock T-cycles. DIV ($FF04) is its
/// high byte, so DIV ticks at 16384 Hz (every 256 T-cycles at normal speed),
/// and any write resets the whole counter. TIMA ($FF05) has no clock of its
/// own: it increments on each falling edge of one bit of the counter, while
/// TAC bit 2 is set (Pan Docs "Timer Obscure Behaviour"). On overflow
/// ($FF -> 00) it holds $00 for one M-cycle, then loads TMA and raises the
/// timer interrupt (IF bit 2).
///
/// `cycles` is in CPU-clock T-cycles, not master-clock ones, so a CGB in
/// double speed runs the timer twice as fast. `Engine::tick_cycles` hands us
/// `t.cpu_scaled(speed)`. TAC picks the counter bit (normal-speed rates):
///   TAC 00: bit 9, 4096 Hz   (every 1024 T)
///   TAC 01: bit 3, 262144 Hz (every 16 T)
///   TAC 10: bit 5, 65536 Hz  (every 64 T)
///   TAC 11: bit 7, 16384 Hz  (every 256 T)
pub(crate) struct Timer {
  /// The internal counter. DIV is its high byte.
  counter: u16,
  tima: u8,
  tma: u8,
  tac: u8,
  overflow: Overflow,
  /// DMG's TAC write glitch on enable (see `write`); CGB lacks it.
  dmg: bool,
}

/// Where TIMA is in an overflow.
#[derive(
  Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize,
)]
enum Overflow {
  Idle,
  /// TIMA reads $00. The reload lands in `remaining` T-cycles.
  Pending {
    remaining: u8,
  },
  /// TIMA has just been loaded from TMA. Writes to TIMA are ignored for
  /// `remaining` T-cycles (the reload M-cycle).
  Reloaded {
    remaining: u8,
  },
}

/// The overflow reload is one M-cycle late (Pan Docs "Timer Overflow Behavior").
const RELOAD_DELAY: u8 = 4;

impl Timer {
  pub fn new_in_mode(mode: SystemMode) -> Self {
    // DMG's counter is left at $ABCF after the boot ROM, so DIV reads $AB.
    // The low bits put its steps one T-cycle into each M-cycle: Mooneye
    // boot_div pins the M-cycle and boot_sclk_align the T-cycle (with the
    // serial clock's offset). The CGB value is not checked, so it starts at
    // zero.
    let counter = match mode {
      SystemMode::Dmg => 0xABCF,
      SystemMode::Cgb => 0,
    };
    Self {
      counter,
      tima: 0,
      tma: 0,
      tac: 0,
      overflow: Overflow::Idle,
      dmg: mode == SystemMode::Dmg,
    }
  }

  /// The internal counter, which also clocks the serial port.
  pub(crate) fn counter(&self) -> u16 {
    self.counter
  }

  pub fn read(&self, address: u16) -> u8 {
    debug_assert_matches!(
      address,
      0xFF04..=0xFF07,
      "timer read out of range: {address:#06X}"
    );

    match address {
      0xFF04 => (self.counter >> 8) as u8,
      0xFF05 => self.tima,
      0xFF06 => self.tma,
      // TAC: only bits 2-0 exist; bits 7-3 read 1 (Mooneye
      // acceptance/bits/unused_hwio-GS writes $00 and expects $F8).
      // The tick below masks what it uses, so forcing here only
      // affects the read-back.
      0xFF07 => self.tac | 0xF8,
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
      // A DIV write resets the whole counter. If the selected bit was high,
      // clearing it is a falling edge, which ticks TIMA (Pan Docs "Timer
      // Obscure Behaviour").
      0xFF04 => {
        let before = self.signal();
        self.counter = 0;
        if before {
          self.increment_tima();
        }
      }
      0xFF05 => match self.overflow {
        // A write while TIMA reads $00 cancels the reload and the interrupt.
        Overflow::Pending { .. } => {
          self.overflow = Overflow::Idle;
          self.tima = value;
        }
        // A write in the reload M-cycle is ignored.
        Overflow::Reloaded { .. } => {}
        Overflow::Idle => self.tima = value,
      },
      0xFF06 => {
        self.tma = value;
        // A TMA write in the reload M-cycle is also copied into TIMA.
        if matches!(self.overflow, Overflow::Reloaded { .. }) {
          self.tima = value;
        }
      }
      0xFF07 => {
        // Only the low 3 bits are stored; the rest read back as 1
        // (see `read` above). Changing the enable or the selected bit can
        // drop the detector's input, which is a falling edge too.
        let before = self.signal();
        let was_enabled = self.tac & 0x04 != 0;
        self.tac = value & 0x07;
        if before && !self.signal() {
          self.increment_tima();
        }
        // The write shares a clock edge with the counter's last step, so the
        // detector pairs the new TAC with the bit as it was before that step:
        // enabling the timer just as the selected bit falls still counts the
        // fall (Mooneye rapid_toggle). Not on CGB (Gambatte tima
        // tc0x_1stopstart_offset2).
        let bit = self.selected_bit();
        let fell =
          self.counter.wrapping_sub(1) & bit != 0 && self.counter & bit == 0;
        if self.dmg && !was_enabled && self.tac & 0x04 != 0 && fell {
          self.increment_tima();
        }
      }
      _ => {}
    }
  }

  #[inline]
  pub fn tick(&mut self, cycles: TCycles, mem: &mut Memory) {
    // Idle fast path: with no overflow in flight, the falling edges of the
    // selected bit in the span are a count of multiples of its period
    // crossed, and TIMA absorbs them unless it would overflow. The step loop
    // below handles everything else, with identical results. Wasm only: it
    // does not inline the step loop and gains about 3% from this, while
    // native, which unrolls the loop, loses 3-4% on timer-heavy ROMs.
    #[cfg(target_arch = "wasm32")]
    let n = cycles.0;
    #[cfg(target_arch = "wasm32")]
    if self.overflow == Overflow::Idle && n <= 0xFFFF {
      let edges = if self.tac & 0x04 == 0 {
        0
      } else {
        // The bit's period is twice its weight: 2^(bit + 1).
        let k = [10, 4, 6, 8][usize::from(self.tac & 0x03)];
        let c = u32::from(self.counter);
        ((c + n) >> k) - (c >> k)
      };
      if edges == 0 || u32::from(self.tima) + edges <= 0xFF {
        self.counter = self.counter.wrapping_add(n as u16);
        self.tima += edges as u8;
        return;
      }
    }
    // One T-cycle at a time: the counter, the falling edges and the reload
    // delay all need T-cycle resolution. The cost is a few cheap steps per
    // T-cycle, which is well inside a frame's budget.
    for _ in 0..cycles.0 {
      self.step_overflow(mem);
      let before = self.signal();
      self.counter = self.counter.wrapping_add(1);
      if before && !self.signal() {
        self.increment_tima();
      }
    }
  }

  /// The counter bit TAC selects.
  fn selected_bit(&self) -> u16 {
    match self.tac & 0x03 {
      0 => 1 << 9,
      1 => 1 << 3,
      2 => 1 << 5,
      _ => 1 << 7,
    }
  }

  /// The falling-edge detector's input: TAC enable AND the selected bit.
  fn signal(&self) -> bool {
    self.tac & 0x04 != 0 && self.counter & self.selected_bit() != 0
  }

  /// One TIMA increment, from a falling edge. Overflow starts the reload.
  fn increment_tima(&mut self) {
    if self.tima == 0xFF {
      self.tima = 0;
      self.overflow = Overflow::Pending {
        remaining: RELOAD_DELAY,
      };
    } else {
      self.tima += 1;
    }
  }

  /// Advance an overflow by one T-cycle. The reload lands when the delay
  /// runs out and raises the interrupt. The reload window then lasts the
  /// same delay.
  fn step_overflow(&mut self, mem: &mut Memory) {
    self.overflow = match self.overflow {
      Overflow::Idle => Overflow::Idle,
      Overflow::Pending { remaining: 1 } => {
        self.tima = self.tma;
        mem.request_interrupt(Interrupts::TIMER);
        Overflow::Reloaded {
          remaining: RELOAD_DELAY,
        }
      }
      Overflow::Pending { remaining } => Overflow::Pending {
        remaining: remaining - 1,
      },
      Overflow::Reloaded { remaining: 1 } => Overflow::Idle,
      Overflow::Reloaded { remaining } => Overflow::Reloaded {
        remaining: remaining - 1,
      },
    };
  }
}

impl Timer {
  /// Snapshot the timer's registers and its counter. The counter matters:
  /// restoring the registers without its phase would make the next overflow
  /// land at a different T-cycle from the state it was taken from.
  pub(crate) fn snapshot(&self) -> TimerSaveState {
    TimerSaveState {
      counter: self.counter,
      tima: self.tima,
      tma: self.tma,
      tac: self.tac,
      overflow: self.overflow,
    }
  }

  /// Restore the timer from a snapshot.
  pub(crate) fn restore(&mut self, state: &TimerSaveState) {
    self.counter = state.counter;
    self.tima = state.tima;
    self.tma = state.tma;
    self.tac = state.tac;
    self.overflow = state.overflow;
  }

  /// Reset DIV as STOP does (Pan Docs "$FF04 — DIV").
  pub(crate) fn reset_div(&mut self) {
    self.write(0xFF04, 0);
  }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct TimerSaveState {
  counter: u16,
  tima: u8,
  tma: u8,
  tac: u8,
  overflow: Overflow,
}

#[cfg(test)]
mod tests {
  use super::*;

  /// A timer with its counter at zero and TAC set to `tac`.
  fn timer(tac: u8) -> Timer {
    Timer {
      counter: 0,
      tima: 0,
      tma: 0,
      tac,
      overflow: Overflow::Idle,
      dmg: true,
    }
  }

  #[test]
  fn div_is_the_high_byte_of_the_counter() {
    let mut mem = Memory::new();
    let mut t = timer(0);
    t.tick(TCycles(255), &mut mem);
    assert_eq!(t.read(0xFF04), 0);
    t.tick(TCycles(1), &mut mem);
    assert_eq!(t.read(0xFF04), 1);
  }

  #[test]
  fn tac_00_counts_every_1024_t_cycles() {
    let mut mem = Memory::new();
    let mut t = timer(0b100);
    t.tick(TCycles(1023), &mut mem);
    assert_eq!(t.read(0xFF05), 0);
    t.tick(TCycles(1), &mut mem);
    assert_eq!(t.read(0xFF05), 1);
  }

  #[test]
  fn tac_01_counts_every_16_t_cycles() {
    let mut mem = Memory::new();
    let mut t = timer(0b101);
    t.tick(TCycles(16), &mut mem);
    assert_eq!(t.read(0xFF05), 1);
    t.tick(TCycles(15), &mut mem);
    assert_eq!(t.read(0xFF05), 1);
  }

  #[test]
  fn timer_stops_while_disabled() {
    let mut mem = Memory::new();
    let mut t = timer(0b001);
    t.tick(TCycles(4096), &mut mem);
    assert_eq!(t.read(0xFF05), 0);
  }

  /// Clearing DIV while bit 3 is high (TAC 01) is a falling edge.
  #[test]
  fn div_write_ticks_tima_when_the_selected_bit_is_high() {
    let mut mem = Memory::new();
    let mut t = timer(0b101);
    t.tick(TCycles(8), &mut mem);
    t.write(0xFF04, 0);
    assert_eq!(t.read(0xFF05), 1);
  }

  #[test]
  fn div_write_does_not_tick_tima_when_the_selected_bit_is_low() {
    let mut mem = Memory::new();
    let mut t = timer(0b101);
    t.tick(TCycles(4), &mut mem);
    t.write(0xFF04, 0);
    assert_eq!(t.read(0xFF05), 0);
  }

  /// Disabling TAC while the selected bit is high drops the detector's input.
  #[test]
  fn disabling_tac_ticks_tima_when_the_selected_bit_is_high() {
    let mut mem = Memory::new();
    let mut t = timer(0b101);
    t.tick(TCycles(8), &mut mem);
    t.write(0xFF07, 0b001);
    assert_eq!(t.read(0xFF05), 1);
  }

  /// The reload lands one M-cycle after the overflow, and only then is the
  /// interrupt raised.
  #[test]
  fn overflow_reloads_tma_one_m_cycle_late() {
    let mut mem = Memory::new();
    let mut t = timer(0b101);
    t.tma = 0xAB;
    t.tima = 0xFF;
    t.tick(TCycles(16), &mut mem);
    assert_eq!((t.read(0xFF05), mem.interrupt_flags() & 0x04), (0, 0));
    t.tick(TCycles(3), &mut mem);
    assert_eq!((t.read(0xFF05), mem.interrupt_flags() & 0x04), (0, 0));
    t.tick(TCycles(1), &mut mem);
    assert_eq!((t.read(0xFF05), mem.interrupt_flags() & 0x04), (0xAB, 0x04));
  }

  #[test]
  fn tima_write_during_the_overflow_cycle_cancels_the_reload() {
    let mut mem = Memory::new();
    let mut t = timer(0b101);
    t.tma = 0xAB;
    t.tima = 0xFF;
    t.tick(TCycles(16), &mut mem);
    t.write(0xFF05, 0x42);
    t.tick(TCycles(10), &mut mem);
    assert_eq!((t.read(0xFF05), mem.interrupt_flags() & 0x04), (0x42, 0));
  }

  #[test]
  fn tima_write_in_the_reload_cycle_is_ignored() {
    let mut mem = Memory::new();
    let mut t = timer(0b101);
    t.tma = 0xAB;
    t.tima = 0xFF;
    t.tick(TCycles(20), &mut mem);
    t.write(0xFF05, 0x11);
    assert_eq!(t.read(0xFF05), 0xAB);
  }

  #[test]
  fn tma_write_in_the_reload_cycle_is_copied_into_tima() {
    let mut mem = Memory::new();
    let mut t = timer(0b101);
    t.tma = 0xAB;
    t.tima = 0xFF;
    t.tick(TCycles(20), &mut mem);
    t.write(0xFF06, 0x77);
    assert_eq!((t.read(0xFF05), t.read(0xFF06)), (0x77, 0x77));
  }
}
