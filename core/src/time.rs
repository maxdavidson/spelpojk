//! Cycle-count units. Three clocks coexist in this codebase and every
//! historical timing bug has been a unit mixup, so the boundary between
//! the CPU and the subsystems is typed:
//!
//! - the CPU reports whole-instruction costs in [`MCycles`]
//!   (1 M-cycle = 4 T-cycles; every cost is an integer by construction)
//! - the subsystems advance in [`TCycles`]
//!   (1 T-cycle = 1 master clock = 1 PPU dot)
//!
//! Subsystem internals keep whatever finer units they need (the APU's
//! wave timer carries sub-T-cycle phase); only the handoff is typed.
//! External drivers (`Engine::tick_cycles`) still speak raw T-cycles.

/// Whole machine cycles. Returned by [`crate::cpu`] per instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct MCycles(pub u32);

/// Master-clock cycles (4.194304 MHz). One PPU dot each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct TCycles(pub u32);

/// CPU clock multiplier. A CGB can run the CPU — and the devices
/// hanging off the CPU clock (timer, DIV, serial, OAM DMA) — at twice
/// the master clock.
///
/// Everything on the master clock (PPU, APU, HDMA) is unaffected, which
/// is why double speed only changes the CPU boundary: subsystem ticks
/// still receive plain master-clock [`TCycles`].
#[derive(
  Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize,
)]
pub enum Speed {
  Normal,
  Double,
}

impl Speed {
  /// Master-clock T-cycles per CPU M-cycle: 4 normally, 2 doubled.
  /// The one place a "constant" is not one — Pan Docs "Clock speeds":
  /// double speed halves the master clocks an M-cycle spans, so the
  /// same M-cycle is 2 T-cycles there and 4 at normal speed.
  pub(crate) const fn t_per_m(self) -> u32 {
    match self {
      Speed::Normal => 4,
      Speed::Double => 2,
    }
  }

  /// How fast CPU-clock devices run per master clock.
  ///
  /// Which devices those are is the non-obvious part: the timer (and
  /// so DIV and TAC), serial and OAM DMA take a `cpu_scaled` count,
  /// while the PPU, APU and HDMA stay on the master clock and take
  /// plain [`TCycles`] (Pan Docs "Clock speeds"). That split is why
  /// `lib.rs` calls `timer.tick(t.cpu_scaled(speed), mem)` while
  /// `apu.tick(t)` and `ppu.tick(t)` one line away do not.
  ///
  /// In double speed DIV therefore runs at 32768 Hz rather than 16384,
  /// and TAC 00 at 8192 Hz rather than 4096 (Pan Docs $FF04, the
  /// double-speed note).
  pub(crate) const fn factor(self) -> u32 {
    match self {
      Speed::Normal => 1,
      Speed::Double => 2,
    }
  }
}

impl MCycles {
  /// Expand to the subsystem unit at the given CPU speed.
  pub(crate) const fn as_t(self, speed: Speed) -> TCycles {
    TCycles(self.0 * speed.t_per_m())
  }
}

impl TCycles {
  /// Scale by the CPU speed, for devices on the CPU clock. One
  /// master-clock period counts once in normal speed and twice in
  /// double speed.
  pub(crate) const fn cpu_scaled(self, speed: Speed) -> TCycles {
    TCycles(self.0 * speed.factor())
  }
}
