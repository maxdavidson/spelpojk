//! Shared harness for the acid2 rendering gates.
//!
//! Both acid2 tests draw a fixed scene and report no PASS/FAIL, so the
//! gate is a pixel comparison against a vendored reference image. The two
//! references encode colours differently, so each test normalises before
//! comparing:
//!
//! - CGB: the reference PNG's indexed palette entries are exact 5-bit
//!   expansions, so RGB inverts losslessly to BGR555 and the framebuffer
//!   is compared directly.
//! - DMG: the reference is 2-bit grayscale holding *shade indices*
//!   (0-3), so the framebuffer is mapped back to its shade index first.
//!   Comparing indices rather than BGR555 keeps the test independent of
//!   which direction the reference counts its grayscale ramp.

use std::collections::BTreeMap;

/// One frame in master-clock T-cycles.
pub const FRAME_CYCLES: u64 = 154 * 456;

/// Frames of settling before the comparison.
pub const WARMUP_FRAMES: u64 = 120;

/// Report a mismatch in a form that localises rather than floods.
///
/// # Panics
///
/// Panics when `bad` is non-empty.
pub fn report(name: &str, total: usize, bad: &[(usize, String)]) {
  let first: Vec<&str> = bad.iter().take(8).map(|(_, d)| d.as_str()).collect();
  let rows = row_histogram(bad);
  let n = bad.len();
  let detail = first.join(", ");
  assert!(
    bad.is_empty(),
    "{name}: {n} of {total} pixels differ\nfirst: {detail}\nper-row counts: {rows:?}"
  );
}

/// Per-row mismatch counts, so a rectangular error reads as one block.
pub fn row_histogram(bad: &[(usize, String)]) -> BTreeMap<usize, usize> {
  let mut rows = BTreeMap::new();
  for (i, _) in bad {
    *rows.entry(i / 160).or_insert(0) += 1;
  }
  rows
}

/// The DMG shade ladder, in the same order `src/ppu.rs` uses.
pub const DMG_GRAY: [u16; 4] = [0x7FFF, 0x56B5, 0x294A, 0x0000];

/// Map a framebuffer pixel back to its DMG shade index.
///
/// Returns `None` for a colour outside the ladder, which is itself a
/// finding: the framebuffer should only ever hold one of the four.
pub fn dmg_shade(pixel: u16) -> Option<u8> {
  DMG_GRAY
    .iter()
    .position(|&g| g == pixel)
    .and_then(|i| u8::try_from(i).ok())
}
