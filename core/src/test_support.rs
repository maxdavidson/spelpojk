//! Helpers shared by the unit tests: ROM images with a valid header.

/// 64 KiB (4 x 16 KiB banks) ROM with a position-dependent pattern, so any
/// mapping error surfaces as a wrong byte.
// Deliberately wraps: position-dependent test pattern.
#[allow(clippy::cast_possible_truncation)]
pub(crate) fn test_rom() -> Vec<u8> {
  (0..0x10000u32)
    .map(|i| (i.wrapping_mul(7) >> 3) as u8)
    .collect()
}

/// Set the header checksum at $014D so the ROM passes validation. Call after
/// the header fields the test cares about are written.
pub(crate) fn fix_header_checksum(rom: &mut [u8]) {
  let mut checksum: u8 = 0;
  for &byte in &rom[0x0134..=0x014C] {
    checksum = checksum.wrapping_sub(byte).wrapping_sub(1);
  }
  rom[0x014D] = checksum;
}
