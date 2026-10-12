//! `cgb-acid2` rendering test: compare the framebuffer to the reference
//! image pixel for pixel.
//!
//! The ROM reports no PASS/FAIL — it draws a fixed scene — so the gate is a
//! byte-exact comparison against the vendored expected frame,
//! `core/tests/roms/cgb-acid2-expected.bin`. The PNG it was first checked
//! against (in the gitignored `screenshots/`) is indexed-4bpp; its 8 palette entries are all
//! exact 5-bit expansions (no rounding), which is what makes the lossless
//! RGB -> BGR555 inversion possible. The reference is committed as raw
//! BGR555 (`cgb-acid2-expected.bin`) so the test does not carry a PNG
//! decoder and stays hermetic.
//!
//! acid2's scene depends on CGB palette RAM, double-speed and sprite
//! priority, so this is a broad PPU gate rather than a narrow one. It
//! passes pixel-exact today; its history is a tour of the PPU fixes —
//! the window line counter (hidden lines must not advance it), CGB
//! LCDC.0 as priority-not-blank, and CGB sprite priority as OAM-order
//! only (the "mole" sprite at OAM 28 loses to the yellow square at OAM
//! 27 despite its lower X).

use spelpojk::SystemMode;

/// One frame in master-clock T-cycles.
const FRAME_CYCLES: u64 = 154 * 456;

/// Frames to run before comparing. acid2 settles its scene well inside
/// this; the extra frames are cheap insurance against a slow start.
const WARMUP_FRAMES: u64 = 120;

#[test]
fn cgb_acid2_matches_reference() {
  let rom: &'static [u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/roms/cgb-acid2.gbc"
  ));
  let expected: &'static [u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/roms/cgb-acid2-expected.bin"
  ));

  // CGB-only ROM; be explicit so a future auto-detect change cannot
  // silently boot it as DMG.
  let mut emu = spelpojk::Engine::try_new_with_options(
    rom,
    &spelpojk::EngineOptions {
      mode: Some(SystemMode::Cgb),
    },
  )
  .expect("cgb-acid2 must build");

  for _ in 0..WARMUP_FRAMES {
    emu.tick_cycles(FRAME_CYCLES);
    let _ = emu.take_audio();
  }

  let fb = emu.completed_frame();
  assert_eq!(fb.len(), expected.len() / 2, "framebuffer size");

  let want: Vec<u16> = expected
    .as_chunks::<2>().0.iter()
    .map(|c| u16::from_le_bytes([c[0], c[1]]))
    .collect();

  let bad: Vec<(usize, u16, u16)> = fb
    .iter()
    .zip(want.iter())
    .enumerate()
    .filter(|(_, (got, want))| got != want)
    .map(|(i, (got, want))| (i, *got, *want))
    .collect();

  if !bad.is_empty() {
    // Report the first few as (x, y) so the mismatch is localisable, and
    // a row histogram so a whole-region error reads as one block rather
    // than thousands of lines.
    let mut rows = std::collections::BTreeMap::new();
    for (i, _, _) in &bad {
      *rows.entry(i / 160).or_insert(0usize) += 1;
    }
    let sample: Vec<String> = bad
      .iter()
      .take(8)
      .map(|(i, got, want)| {
        format!(
          "({:3},{:3}) got {got:04X} want {want:04X}",
          i % 160,
          i / 160
        )
      })
      .collect();
    panic!(
      "{} of {} pixels differ\nfirst: {}\nper-row counts: {:?}",
      bad.len(),
      fb.len(),
      sample.join(", "),
      rows,
    );
  }
}
