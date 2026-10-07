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
//! External drivers (`Emulator::tick_cycles`) still speak raw T-cycles.

/// Whole machine cycles. Returned by [`crate::cpu`] per instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct MCycles(pub u32);

/// Master-clock cycles (4.194304 MHz). One PPU dot each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct TCycles(pub u32);

impl MCycles {
  /// Expand to the subsystem unit.
  pub(crate) const fn as_t(self) -> TCycles {
    TCycles(self.0 * 4)
  }
}
