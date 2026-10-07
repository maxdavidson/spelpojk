//! Interrupt flags shared by every device that raises them.
//!
//! IF ($FF0F) and IE ($FFFF) agree bit-for-bit; the CPU services the
//! lowest set bit first. Naming the bits once here keeps the dispatch
//! table, the PPU/timer/joypad request sites, and the priority order
//! in one auditable place instead of scattering magic numbers.

use bitflags::bitflags;

bitflags! {
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub(crate) struct Interrupts: u8 {
    const VBLANK = 0x01;
    const STAT = 0x02;
    const TIMER = 0x04;
    const SERIAL = 0x08;
    const JOYPAD = 0x10;
  }
}

impl Interrupts {
  /// Priority-ordered (flag, vector) dispatch table: lowest set bit
  /// wins, VBLANK first.
  pub(crate) const VECTORS: [(Self, u16); 5] = [
    (Self::VBLANK, 0x40),
    (Self::STAT, 0x48),
    (Self::TIMER, 0x50),
    (Self::SERIAL, 0x58),
    (Self::JOYPAD, 0x60),
  ];
}
