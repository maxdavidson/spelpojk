//! Video frame atomicity: what a frontend sees when it reads the framebuffer
//! at an arbitrary point in the emulated frame.
//!
//! The PPU renders one scanline at a time, as each line ends. If those lines
//! land in the *same* buffer a frontend reads, then a read taken mid-frame gets
//! a vertical split: the top of the picture from the frame being drawn, the
//! bottom from the frame before it. That is the classic tearing artifact, and
//! it is not a frontend bug — it is the shape of the buffer.
//!
//! These tests pin that shape down so the fix (a back buffer that swaps in on
//! `VBlank`, like an LCD latching its row drivers) has something to fail against.
use crate::test_support::fix_header_checksum;

use crate::Engine;
use crate::instr::{Instruction as I, Reg8};

/// Assemble a program into bytes.
fn asm(program: &[I]) -> Vec<u8> {
  program.iter().copied().flat_map(I::encoding).collect()
}

/// 32 KiB zeroed ROM with a valid header (mapper None, matching size, valid
/// checksum), carrying a program that enables the LCD and then spins.
fn base_rom() -> Vec<u8> {
  let mut rom = vec![0u8; 32 * 1024];
  rom[0x0147] = 0x00; // Mapper None
  rom[0x0148] = 0x00; // 2 banks (32 KiB)
    fix_header_checksum(&mut rom);

  // $91 = LCD on, unsigned tiles, BG map $9800, BG enabled. Everything else is
  // what a blank screen needs: no window, no sprites.
  let boot = asm(&[
    I::LdR8N(Reg8::A, 0x91),
    I::LdhStore(0x40), // LCDC
    I::Jr(-2),         // spin: this frame's output is the PPU's business
  ]);
  rom[0x0100..0x0100 + boot.len()].copy_from_slice(&boot);
  rom
}

/// The two DMG shades a blank screen can show, as BGP selects between them.
/// `DMG_GRAY` is [white, light, dark, black]; BGP bits 0-1 pick the shade for
/// colour ID 0, which is what every pixel of a zeroed tilemap is.
const SHADE_WHITE: u16 = 0x7FFF;
const SHADE_LIGHT: u16 = 0x56B5;

/// Advance the PPU until it reaches `target` LY.
///
/// Steps are 100 T-cycles, well under one 456-cycle scanline and well over the
/// longest instruction, so no LY value can be stepped over.
fn advance_to_line(emu: &mut Engine, target: u8) {
  for _ in 0..20_000 {
    if emu.read(0xFF44) == target {
      return;
    }
    emu.tick_cycles(100);
  }
  panic!("never reached LY {target}");
}

/// The distinct pixel values found in one scanline row.
fn row_values(emu: &Engine, y: usize) -> Vec<u16> {
  let fb = emu.back_buffer();
  let base = y * 160;
  let mut out = Vec::new();
  for &p in &fb[base..base + 160] {
    if !out.contains(&p) {
      out.push(p);
    }
  }
  out
}

/// A frontend reading the framebuffer mid-frame sees a vertical split.
///
/// This is the reproduction: settle on a complete frame, change the palette,
/// advance a *partial* frame, and look at what the buffer holds.
#[test]
fn read_mid_frame_yields_a_split_buffer() {
  let rom = base_rom();
  let mut emu = Engine::try_new(rom).expect("valid ROM");

  // Let the boot program run so the LCD is on.
  emu.tick_cycles(4_000);
  // Clear the logo the boot ROM leaves in VRAM (the (R) tile shows even
  // with a blank header), with the LCD off so the writes land.
  let lcdc = emu.read(0xFF40);
  emu.write(0xFF40, 0);
  for a in 0x8000..0xA000u16 {
    emu.write(a, 0);
  }
  emu.write(0xFF40, lcdc);

  // Settle: run until a whole frame has been published under the white
  // palette. Pacing on `frames_completed` rather than on a cycle count
  // means this really is a frame boundary, wherever the PPU happened to be.
  emu.write(0xFF47, 0xE4); // BGP: colour ID 0 -> shade 0
  let before = emu.frames_completed();
  while emu.frames_completed() == before {
    emu.tick_cycles(456);
  }
  let whole = emu.completed_frame().to_vec();
  assert!(
    whole.iter().all(|&p| p == SHADE_WHITE),
    "a blank screen under BGP=0xE4 must publish a uniformly shade-0 frame"
  );

  // Change the palette, then advance only part of a frame: lines 0..15 are
  // drawn with the new palette and the rest of the screen is untouched.
  emu.write(0xFF47, 0xE5); // BGP: colour ID 0 -> shade 1
  advance_to_line(&mut emu, 16);

  // The render buffer still holds a split -- that is the buffer the PPU is
  // writing into, and observing it is how the line renderer is tested. Which
  // stale content sits in the untouched half depends on which of the two
  // buffers this frame is drawing into, so the assertion is only that the
  // half is *not* the new shade.
  let drawn_new = (0..16).all(|y| row_values(&emu, y) == vec![SHADE_LIGHT]);
  let drawn_stale = (16..144).all(|y| row_values(&emu, y) != vec![SHADE_LIGHT]);
  assert!(
    drawn_new && drawn_stale,
    "the render buffer should be mid-frame: top 16 lines new, the rest not. \
     Got top={:?} bottom={:?}",
    (0..16).map(|y| row_values(&emu, y)).collect::<Vec<_>>(),
    (16..144).map(|y| row_values(&emu, y)).collect::<Vec<_>>()
  );

  // ...but the published frame is untouched, and therefore whole. A host
  // blitting this at any instant sees exactly one frame, never two halves
  // of different ones.
  assert_eq!(
    emu.completed_frame(),
    whole.as_slice(),
    "the published frame must still be the last complete one while the PPU \
     is mid-frame, not a split of two"
  );
}

/// The published frame only changes at frame boundaries.
#[test]
fn published_frame_swaps_in_at_vblank() {
  let rom = base_rom();
  let mut emu = Engine::try_new(rom).expect("valid ROM");
  emu.tick_cycles(4_000);

  emu.write(0xFF47, 0xE4); // shade 0
  let first = emu.frames_completed();
  while emu.frames_completed() == first {
    emu.tick_cycles(456);
  }
  let white = emu.completed_frame().to_vec();

  // Flip to the other shade and wait for the next boundary.
  emu.write(0xFF47, 0xE5); // shade 1
  let second = emu.frames_completed();
  while emu.frames_completed() == second {
    emu.tick_cycles(456);
  }
  let light = emu.completed_frame().to_vec();

  assert_ne!(
    light.as_slice(),
    white.as_slice(),
    "a new frame must have been published after the palette change"
  );
  assert!(
    light.iter().all(|&p| p == SHADE_LIGHT),
    "the frame published after the palette change must be entirely the new \
     shade, not partly new and partly old"
  );
}
