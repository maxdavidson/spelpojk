//! Playable frontend: window + keyboard + 60 fps pacing + audio.
//!
//! Usage: play <rom>
//! Keys: arrows = directions, Z = A, X = B, Enter = Start,
//! Space = Select, Esc = quit.
//!
//! The ROM stays outside the repo (see `roms-local/`, gitignored).
//! Battery RAM (<rom>.sav) loads at boot and saves on exit.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::{BufferSize, SampleRate, Stream, StreamConfig};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use minifb::{Key, Scale, Window, WindowOptions};
use spelpojk::{Button, Emulator};

/// One frame = 154 lines x 456 T-cycles. paced to ~60 fps below.
const FRAME_CYCLES: u64 = 154 * 456;
const FPS_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / 60);

/// Host audio output: a 44.1 kHz mono stream fed from the APU's
/// per-frame sample drain. Construction never fails the frontend:
/// no device (or an unsupported format) yields `None` and the game
/// runs silent. Underruns play zeros.
struct AudioOut {
  queue: Arc<Mutex<VecDeque<i16>>>,
  _stream: Stream,
}

impl AudioOut {
  fn try_new() -> Option<Self> {
    let device = cpal::default_host().default_output_device()?;
    let config = StreamConfig {
      channels: 1,
      sample_rate: SampleRate(44_100),
      buffer_size: BufferSize::Default,
    };
    let queue = Arc::new(Mutex::new(VecDeque::new()));
    let producer = queue.clone();
    let stream = device
      .build_output_stream(
        &config,
        move |data: &mut [i16], _| {
          let mut q =
            producer.lock().expect("audio queue lock must not fail");
          for s in data.iter_mut() {
            *s = q.pop_front().unwrap_or(0);
          }
        },
        |e| eprintln!("audio error: {e}"),
        None,
      )
      .ok()?;
    stream.play().ok()?;
    Some(Self { queue, _stream: stream })
  }

  /// Queue a frame's samples; drops the oldest past ~1 s of backlog so
  /// a stalled consumer cannot grow memory without bound.
  fn push(&self, samples: &[i16]) {
    let mut q = self.queue.lock().expect("audio queue lock must not fail");
    while q.len() > 44_100 {
      q.pop_front();
    }
    q.extend(samples);
  }
}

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

  // Audio: silent fallback when no output device is available.
  // Retried periodically so devices appearing later (wake/unlock,
  // headphones plugged in) are picked up without a restart.
  let mut audio = AudioOut::try_new();
  if audio.is_none() {
    eprintln!("(no audio output device; running silent)");
  }
  let mut audio_retry = Instant::now();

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

    // Drain this frame's audio (~735 samples) into the output stream.
    // Always drained, even when silent, to bound APU memory.
    let samples = emu.take_audio();
    if let Some(audio) = &audio {
      audio.push(&samples);
    } else if audio_retry.elapsed() > Duration::from_secs(5) {
      audio_retry = Instant::now();
      if let Some(retry) = AudioOut::try_new() {
        eprintln!("(audio output device found; sound on)");
        retry.push(&samples);
        audio = Some(retry);
      }
    }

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
