//! `dmg-acid2` rendering test.
//!
//! The ROM draws a fixed scene and reports no PASS/FAIL, so the gate is a
//! pixel comparison against the vendored expected frame,
//! `core/tests/roms/dmg-acid2-expected.bin`, which holds shade *indices*, one
//! per pixel. (The PNG it was first checked against lives in the gitignored
//! `screenshots/` directory and is not in the repo.) The framebuffer
//! is mapped back to its shade index first: comparing indices rather than
//! BGR555 keeps the test independent of which way the reference counts its
//! ramp, and a colour outside the four-shade ladder is its own finding.
//!
//! MIT-licensed by its author; the vendored ROM carries its own LICENSE.
//!
//! Passes pixel-exact today (as shade indices). Its history is the
//! window line-counter fix: hidden lines must not advance `win_line`,
//! which had smeared the shared 112-128 band.

mod acid2_common;

use acid2_common::{FRAME_CYCLES, WARMUP_FRAMES, dmg_shade, report};

#[test]
fn dmg_acid2_matches_reference() {
  let rom: &'static [u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/roms/dmg-acid2.gb"
  ));
  let expected: &'static [u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/roms/dmg-acid2-expected.bin"
  ));

  // DMG-only ROM (header says so); run it in DMG mode whatever the
  // auto-detect decides.
  let mut emu = spelpojk::Engine::try_new_with_options(
    rom,
    &spelpojk::EngineOptions {
      mode: Some(spelpojk::SystemMode::Dmg),
    },
  )
  .expect("dmg-acid2 must build");

  for _ in 0..WARMUP_FRAMES {
    emu.tick_cycles(FRAME_CYCLES);
    let _ = emu.take_audio();
  }

  let fb = emu.completed_frame();
  assert_eq!(fb.len(), 160 * 144, "framebuffer size");

  let bad: Vec<(usize, String)> = fb
    .iter()
    .enumerate()
    .filter_map(|(i, &px)| {
      let want =
        u8::try_from(u16::from_le_bytes([expected[i * 2], expected[i * 2 + 1]]))
          .expect("expected shade index fits a byte");
      match dmg_shade(px) {
        Some(got) if got == want => None,
        Some(got) => Some((
          i,
          format!("({:3},{:3}) shade {got} want {want}", i % 160, i / 160),
        )),
        None => Some((
          i,
          format!(
            "({:3},{:3}) colour {px:04X} not in DMG ladder",
            i % 160,
            i / 160
          ),
        )),
      }
    })
    .collect();

  report("dmg_acid2", fb.len(), &bad);
}
