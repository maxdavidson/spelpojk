//! Playable frontend: window + keyboard + 60 fps pacing.
//!
//! Usage: play <rom>
//! Keys: arrows = directions, Z = A, X = B, Enter = Start,
//! Space = Select, Esc = quit. Silent (no audio synthesis yet).
//!
//! The ROM stays outside the repo (see `roms-local/`, gitignored).
//! Battery RAM (<rom>.sav) loads at boot and saves on exit.

use std::time::{Duration, Instant};

use minifb::{Key, Scale, Window, WindowOptions};
use spelpojk::{Button, Emulator};

/// One frame = 154 lines x 456 T-cycles. paced to ~60 fps below.
const FRAME_CYCLES: u64 = 154 * 456;
const FPS_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / 60);

/// BGR555 pixel to 0x00RRGGBB.
fn to_rgb(pixel: u16) -> u32 {
  let r = u32::from(pixel & 0x1F);
  let g = u32::from((pixel >> 5) & 0x1F);
  let b = u32::from((pixel >> 10) & 0x1F);
  let expand = |c: u32| (c << 3) | (c >> 2);
  (expand(r) << 16) | (expand(g) << 8) | expand(b)
}

fn main() {
  let rom_path = std::env::args()
    .nth(1)
    .unwrap_or_else(|| panic!("Usage: play <rom>"));
  let rom = std::fs::read(&rom_path).expect("failed to read ROM");
  let mut emu = Emulator::new(rom);

  // Battery-backed RAM: `<rom>.sav` next to the ROM. Load at boot
  // (missing file is a no-op), save on exit.
  let sav_path = std::path::Path::new(&rom_path).with_extension("sav");
  emu.load_battery(&sav_path).expect("failed to load battery RAM");

  let mut window = Window::new(
    "spelpojk",
    160,
    144,
    WindowOptions { scale: Scale::X4, ..WindowOptions::default() },
  )
  .expect("failed to open window");
  eprintln!("arrows=directions Z=A X=B Enter=Start Space=Select Esc=quit");

  // Reused every frame: no per-frame allocation in the hot loop.
  let mut buffer = vec![0u32; 160 * 144];
  let keys = [
    (Key::Right, Button::Right),
    (Key::Left, Button::Left),
    (Key::Up, Button::Up),
    (Key::Down, Button::Down),
    (Key::Z, Button::A),
    (Key::X, Button::B),
    (Key::Enter, Button::Start),
    (Key::Space, Button::Select),
  ];

  while window.is_open() && !window.is_key_down(Key::Escape) {
    let frame_start = Instant::now();

    for (key, button) in &keys {
      emu.set_button_pressed(*button, window.is_key_down(*key));
    }
    emu.tick_cycles(FRAME_CYCLES);

    for (i, pixel) in emu.framebuffer().pixels.iter().enumerate() {
      buffer[i] = to_rgb(*pixel);
    }
    if window.update_with_buffer(&buffer, 160, 144).is_err() {
      break;
    }

    let elapsed = frame_start.elapsed();
    if elapsed < FPS_INTERVAL {
      std::thread::sleep(FPS_INTERVAL - elapsed);
    }
  }

  if let Err(e) = emu.save_battery(&sav_path) {
    eprintln!("warning: failed to save battery RAM: {e}");
  }
}
