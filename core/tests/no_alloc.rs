//! The emulation loop allocates nothing once warm: a frame's work, audio
//! drained the way the web worker drains it, touches no allocator. Counted by
//! a global allocator, per thread so the harness's other threads do not count.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::path::PathBuf;

use spelpojk_core::Engine;

struct Counting;

thread_local! {
  static ALLOCS: Cell<usize> = const { Cell::new(0) };
}

#[allow(unsafe_code)]
unsafe impl GlobalAlloc for Counting {
  unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
    ALLOCS.with(|c| c.set(c.get() + 1));
    unsafe { System.alloc(layout) }
  }

  unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
    unsafe { System.dealloc(ptr, layout) }
  }

  unsafe fn realloc(
    &self,
    ptr: *mut u8,
    layout: Layout,
    new_size: usize,
  ) -> *mut u8 {
    ALLOCS.with(|c| c.set(c.get() + 1));
    unsafe { System.realloc(ptr, layout, new_size) }
  }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

const FRAME_CYCLES: u64 = 154 * 456;

/// One frame, then the audio copied out and consumed, as the worker does.
fn frame(engine: &mut Engine, out: &mut [i16]) {
  engine.tick_to_vblank(2 * FRAME_CYCLES);
  let buf = engine.audio_buffer();
  let n = buf.len().min(out.len());
  out[..n].copy_from_slice(&buf[..n]);
  engine.consume_audio(n / 2);
}

/// Allocations over `frames` frames, after a warm-up that lets buffers grow.
fn allocations(rom: Vec<u8>, frames: u32) -> usize {
  let mut engine = Engine::new(rom).expect("boot rom");
  let mut out = vec![0i16; 8192];
  for _ in 0..120 {
    frame(&mut engine, &mut out);
  }
  let before = ALLOCS.with(Cell::get);
  for _ in 0..frames {
    frame(&mut engine, &mut out);
  }
  ALLOCS.with(Cell::get) - before
}

fn rom(name: &str) -> Vec<u8> {
  let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
    .join("tests/roms")
    .join(name);
  std::fs::read(path).expect("read rom")
}

#[test]
fn a_warm_frame_allocates_nothing() {
  for name in [
    "dmg-acid2.gb",
    "cgb-acid2.gbc",
    "blargg/cpu_instrs_individual/01-special.gb",
    "blargg/dmg_sound_singles/01-registers.gb",
  ] {
    assert_eq!(allocations(rom(name), 600), 0, "{name}");
  }
}

/// Any ROM, for a game the repository does not ship: `NO_ALLOC_ROM=path`.
#[test]
fn a_warm_frame_of_a_given_rom_allocates_nothing() {
  let Ok(path) = std::env::var("NO_ALLOC_ROM") else {
    return;
  };
  let rom = std::fs::read(&path).expect("read rom");
  assert_eq!(allocations(rom, 3000), 0, "{path}");
}
