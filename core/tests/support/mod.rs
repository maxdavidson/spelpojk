//! Helpers shared by the integration tests. Each test crate pulls this in
//! with `mod support;`.

/// Set the header checksum at $014D so the ROM passes validation. Call after
/// the header fields the test cares about are written.
pub fn fix_header_checksum(rom: &mut [u8]) {
  let mut checksum: u8 = 0;
  for &byte in &rom[0x0134..=0x014C] {
    checksum = checksum.wrapping_sub(byte).wrapping_sub(1);
  }
  rom[0x014D] = checksum;
}
