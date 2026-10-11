//! Visual debugging: run a ROM headless and dump framebuffer PNGs.
//!
//! Usage: screenshot <rom> <frames> <every> <out-prefix> [--press=BTN@FROM-TO]...
//! Runs <frames> frames (70224 T-cycles each) and writes
//! `<out-prefix>-<frame>.png` every <every> frames. ROMs and screenshots
//! live outside the repo (`roms-local/`, `screenshots/`).
use std::env;

use spelpojk_desktop::png::write_png;

/// BGR555 pixel to 24-bit RGB.
fn to_rgb(pixel: u16) -> [u8; 3] {
  let r = (pixel & 0x1F) as u8;
  let g = ((pixel >> 5) & 0x1F) as u8;
  let b = ((pixel >> 10) & 0x1F) as u8;
  let expand = |c: u8| (c << 3) | (c >> 2);
  [expand(r), expand(g), expand(b)]
}

fn button(name: &str) -> spelpojk::Button {
  use spelpojk::Button::{A, B, Down, Left, Right, Select, Start, Up};
  match name {
    "Right" => Right,
    "Left" => Left,
    "Up" => Up,
    "Down" => Down,
    "A" => A,
    "B" => B,
    "Select" => Select,
    "Start" => Start,
    other => panic!("unknown button {other}"),
  }
}

fn main() {
  // One frame = 154 lines x 456 T-cycles.
  const FRAME_CYCLES: u64 = 154 * 456;
  let args: Vec<String> = env::args().collect();
  if args.len() < 5 {
    eprintln!(
      "Usage: screenshot <rom> <frames> <every> <out-prefix> [--press=BTN@FROM-TO]..."
    );
    std::process::exit(1);
  }
  let frames: u32 = args[2].parse().expect("frames must be a number");
  let every: u32 = args[3].parse().expect("every must be a number");
  // Scripted input: BTN@FROM-TO holds the button from frame FROM
  // (inclusive) to frame TO (exclusive).
  let mut presses: Vec<(spelpojk::Button, u32, u32)> = Vec::new();
  for arg in args.iter().skip(5) {
    let spec = arg.strip_prefix("--press=").expect("want --press=BTN@FROM-TO");
    let (name, range) = spec.split_once('@').expect("want BTN@FROM-TO");
    let (from, to) = range.split_once('-').expect("want FROM-TO");
    presses.push((
      button(name),
      from.parse().expect("FROM must be a number"),
      to.parse().expect("TO must be a number"),
    ));
  }
  let rom = std::fs::read(&args[1]).expect("failed to read ROM");
  let mut emu = spelpojk::Engine::new(rom);
  // Parity with `play`: pick up the `<rom>.sav` battery file when
  // present so scripted runs can start from a saved game.
  let sav_path = spelpojk_desktop::platform::sav_path(&args[1]);
  if let Ok(data) = std::fs::read(&sav_path) {
    emu.load_battery_bytes(&data);
    eprintln!("loaded {}", sav_path.display());
  }

  for frame in 0..frames {
    // A button is held when ANY of its windows covers this frame (later
    // registrations must not clobber earlier ones for the same button).
    for button in [spelpojk::Button::Right, spelpojk::Button::Left,
                   spelpojk::Button::Up, spelpojk::Button::Down,
                   spelpojk::Button::A, spelpojk::Button::B,
                   spelpojk::Button::Select, spelpojk::Button::Start] {
      let held = presses.iter()
        .any(|(b, from, to)| *b == button && *from <= frame && frame < *to);
      emu.set_button_pressed(button, held);
    }
    emu.tick_cycles(FRAME_CYCLES);
    if frame % every == 0 {
      // The completed frame: taken after a whole frame of emulation, so the
      // buffer has just been swapped in and cannot be half-drawn.
      let fb = emu.completed_frame();
      let mut rgb = Vec::with_capacity(fb.len() * 3);
      for &pixel in fb {
        rgb.extend_from_slice(&to_rgb(pixel));
      }
      let path = format!("{}-{:04}.png", args[4], frame);
      if frame == 0
        && let Some(parent) = std::path::Path::new(&path).parent()
      {
        std::fs::create_dir_all(parent).expect("failed to create out dir");
      }
      write_png(&path, 160, 144, &rgb).expect("failed to write PNG");
      eprintln!("wrote {path}");
    }
  }
}
