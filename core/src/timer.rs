use crate::interrupts::Interrupts;
use crate::time::TCycles;
use std::debug_assert_matches;

/// Game Boy timer: DIV, TIMA, TMA, TAC.
///
/// DIV ($FF04) ticks at 16384 Hz (every 256 T-cycles at normal speed);
/// any write resets it to zero. TIMA ($FF05) ticks at the TAC-selected
/// rate while TAC bit 2 is set; on overflow ($FF -> 00) it reloads from
/// TMA ($FF06) and raises the timer interrupt (IF bit 2).
///
/// `cycles` is in CPU-clock T-cycles, not master-clock ones. Pan Docs
/// "Timer and Divider Registers" clocks the timer from the CPU clock,
/// so a CGB in double speed runs it twice as fast, and
/// `Engine::tick_cycles` therefore hands us `t.cpu_scaled(speed)`:
///   normal speed: 4.194304 MHz, one cycle is one master clock
///   double speed: 8.388608 MHz, the caller pre-doubled the count
/// The TAC rates below are the normal-speed frequencies; double speed
/// doubles every one of them.
///   TAC 00: 4096 Hz   (every 1024 T)
///   TAC 01: 262144 Hz (every 16 T)
///   TAC 10: 65536 Hz  (every 64 T)
///   TAC 11: 16384 Hz  (every 256 T)
pub(crate) struct Timer {
  pub(crate) div: u8,
  pub(crate) tima: u8,
  pub(crate) tma: u8,
  pub(crate) tac: u8,
  /// Fractional cycle count toward the next DIV increment.
  pub(crate) div_cycles: u32,
  /// Fractional cycle count toward the next TIMA increment.
  pub(crate) tima_cycles: u32,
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
      // DIV: any write resets it (and its fractional counter). The bit
      // worth spelling out is that the visible $FF04 byte is only the
      // top half of the internal 16-bit counter, so a write clears the
      // low bits as well — and with them the phase `div_cycles`
      // carries, which is why the second store has to be here (Pan Docs
      // "$FF04 — DIV").
      //
      // Not modelled: on hardware that reset can drag the selected
      // counter bit from 1 to 0, which emits a spurious TIMA tick (Pan
      // Docs "Timer obscure behaviour") and a spurious DIV-APU frame
      // step. Nothing here watches an edge, so a DIV write only zeroes
      // the visible byte.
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
        // Only the low 3 bits are stored; the rest read back as 1
        // (see `read` above).
        self.tac = value & 0x07;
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
    //
    // The enable gate is a deliberate divergence: hardware drives TIMA
    // from a falling-edge detector watching the selected bit of the
    // internal 16-bit counter, so clearing TAC bit 2 can still leave a
    // tick in flight, and rewriting TAC so the selected bit drops
    // fires one on the spot (Pan Docs "Timer obscure behaviour").
    // Neither is modelled. The Mooneye acceptance/timer/
    // tim0X_div_trigger family is what exposes it.
    //
    // `div_cycles` survives this early return while `tima_cycles` is
    // zeroed: a modelling choice, not a documented hardware fact.
    if self.tac & 0x04 == 0 {
      self.tima_cycles = 0;
      return;
    }

    // TAC clock-select table (Pan Docs "Timer and Divider Registers").
    // Non-monotonic on purpose: 01 is the fastest setting and 00 the
    // slowest, so a "natural" descending table is off by up to 64x
    // (1024 T against 16 T) on one entry, and still passes every test
    // that never selects TAC 01.
    let interval = match self.tac & 0x03 {
      0 => 1024,
      1 => 16,
      2 => 64,
      _ => 256,
    };

    // TIMA overflow. Simplification: hardware takes an M-cycle over
    // it, so the reload and the interrupt land a cycle late and an
    // $FF05 read inside that cycle returns $00 (Pan Docs "Timer
    // overflow behavior"). None of that M-cycle's corollaries are
    // modelled either: a TIMA write during it cancels the reload and
    // the interrupt, a TIMA write in the next cycle is ignored, and a
    // TMA write during it is copied into TIMA (Mooneye acceptance/timer/
    // tima_reload, tima_write_reloading, tma_write_reloading).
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

impl Timer {
  /// Snapshot the timer's visible registers and its fractional counters.
  ///
  /// The fractional counters matter: restoring the registers without the
  /// phase would make the reload timing diverge within a frame of the
  /// state it was taken from.
  pub(crate) fn snapshot(&self) -> crate::save_state::TimerSaveState {
    crate::save_state::TimerSaveState {
      div: self.div,
      tima: self.tima,
      tma: self.tma,
      tac: self.tac,
      div_cycles: self.div_cycles,
      tima_cycles: self.tima_cycles,
    }
  }

  /// Restore the timer from a snapshot.
  pub(crate) fn restore(&mut self, state: &crate::save_state::TimerSaveState) {
    self.div = state.div;
    self.tima = state.tima;
    self.tma = state.tma;
    self.tac = state.tac;
    self.div_cycles = state.div_cycles;
    self.tima_cycles = state.tima_cycles;
  }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct TimerSaveState {
  pub div: u8,
  pub tima: u8,
  pub tma: u8,
  pub tac: u8,
  pub div_cycles: u32,
  pub tima_cycles: u32,
}
