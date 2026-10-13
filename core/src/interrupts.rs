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
  ///
  /// Pan Docs "Interrupt priorities": "The priorities follow the order
  /// of the bits in the IE and IF registers: Bit 0 (`VBlank`) has the
  /// highest priority, and Bit 4 (Joypad) has the lowest." The order is
  /// the bit position, NOT the order the devices raised their requests,
  /// so the CPU can pick VBLANK over a joypad interrupt that fired
  /// earlier. The five vectors are the fixed low-memory interrupt table
  /// slots at $40/$48/$50/$58/$60.
  ///
  /// These are the addresses the CPU jumps to on dispatch; Pan Docs'
  /// prose and memory map agree on them. Genuine GB ROMs put their
  /// handlers there (Pokemon Crystal's VBLANK handler is at $40 =
  /// `JP $0283`, its STAT handler at $48 = `JP $0552`); the RST slots
  /// at $08/$10/$18/$20/$28 hold unrelated utility code. Dispatch to an
  /// RST slot and a game's interrupt lands in data, so the slot choice
  /// is a hardware fact, not a per-ROM option.
  #[cfg(test)]
  pub(crate) const VECTORS: [(Self, u16); 5] = [
    (Self::VBLANK, 0x40),
    (Self::STAT, 0x48),
    (Self::TIMER, 0x50),
    (Self::SERIAL, 0x58),
    (Self::JOYPAD, 0x60),
  ];
}
