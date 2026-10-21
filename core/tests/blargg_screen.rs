//! Blargg ROMs that report only on screen. They print "Passed" as text in
//! the tilemap and then spin in a `jr $` trap, so the serial and cart-RAM
//! channels the other suites read stay silent. Each test runs the ROM for a
//! fixed number of frames and compares the final screen with a golden hash.
//!
//! The goldens were taken from frames that were checked by eye to read
//! "Passed". A change to the rendered text, or a ROM that reports a failure,
//! changes the hash.

use spelpojk_core::Engine;

/// FNV-1a over the completed frame's pixel words.
fn frame_hash(frame: &[u16]) -> u64 {
  let mut h: u64 = 0xcbf2_9ce4_8422_2325;
  for &px in frame {
    for b in px.to_le_bytes() {
      h ^= u64::from(b);
      h = h.wrapping_mul(0x0100_0000_01b3);
    }
  }
  h
}

/// Run `rom` for `frames` completed frames and return the final screen hash.
fn screen_after(rom: &'static [u8], frames: u32) -> u64 {
  let mut emu = Engine::new(rom).expect("valid ROM");
  for _ in 0..frames {
    emu.tick_to_vblank(200_000);
  }
  frame_hash(emu.completed_frame())
}

/// Both ROMs settle by frame 200 (checked for frames 100 to 1200), so 600
/// frames is comfortably past the verdict.
const FRAMES: u32 = 600;

#[test]
fn halt_bug_reports_passed_on_screen() {
  let rom: &'static [u8] = include_bytes!("roms/blargg/halt_bug.gb");
  assert_eq!(screen_after(rom, FRAMES), 0x655c_3ae9_d19a_c067);
}

#[test]
fn interrupt_time_reports_passed_on_screen() {
  let rom: &'static [u8] = include_bytes!("roms/blargg/interrupt_time.gb");
  assert_eq!(screen_after(rom, FRAMES), 0xfedf_697a_d03e_5839);
}
