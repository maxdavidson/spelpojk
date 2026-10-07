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

/// Host audio output fed from the APU's per-frame sample drain.
/// Construction never fails the frontend: no device yields `None` and
/// the game runs silent. Otherwise the stream adapts to the device's
/// own channel count, sample rate (linear resample from the APU's
/// 44.1 kHz mono), and sample format. Underruns hold the last value.
struct AudioOut {
  state: Arc<Mutex<AudioState>>,
  _stream: Stream,
}

/// Resampler state: 44.1 kHz mono source samples plus the fractional
/// position between the last consumed sample (`prev`) and the queue.
struct AudioState {
  samples: VecDeque<i16>,
  prev: i16,
  frac: f64,
  /// Source samples per output frame: `44_100` / device rate.
  step: f64,
  channels: usize,
}

/// Next mono frame in [-1, 1]: linear interpolation between `prev`
/// and the queue head, holding on underrun. The `f64` position reads
/// as `f32` here; sub-ULP precision there is inaudible.
#[allow(clippy::cast_possible_truncation)]
fn next_mono(state: &mut AudioState) -> f32 {
  while state.frac >= 1.0 {
    state.prev = state.samples.pop_front().unwrap_or(state.prev);
    state.frac -= 1.0;
  }
  let cur = state.samples.front().copied().unwrap_or(state.prev);
  let v = f32::from(state.prev)
    + (f32::from(cur) - f32::from(state.prev)) * state.frac as f32;
  state.frac += state.step;
  v / 32_768.0
}

impl AudioOut {
  fn try_new() -> Option<Self> {
    let device = cpal::default_host().default_output_device()?;
    let supported = match device.default_output_config() {
      Ok(c) => c,
      Err(e) => {
        eprintln!("(audio config unavailable: {e})");
        return None;
      }
    };
    let rate = supported.sample_rate().0;
    let channels = usize::from(supported.channels());
    let config = StreamConfig {
      channels: supported.channels(),
      sample_rate: SampleRate(rate),
      buffer_size: BufferSize::Default,
    };
    let state = Arc::new(Mutex::new(AudioState {
      samples: VecDeque::new(),
      prev: 0,
      frac: 0.0,
      step: 44_100.0 / f64::from(rate),
      channels,
    }));
    let producer = state.clone();
    let build = |config: &StreamConfig| -> Option<Stream> {
      use cpal::SampleFormat::{F32, I16, U16};
      /// f32 [-1, 1] to a device sample. In range by construction;
      /// the truncation lint cannot see that, hence the allows.
      #[allow(clippy::cast_possible_truncation)]
      fn to_i16(v: f32) -> i16 {
        (v * 32_767.0).round() as i16
      }
      #[allow(clippy::cast_possible_truncation)]
      #[allow(clippy::cast_sign_loss)]
      fn to_u16(v: f32) -> u16 {
        (v * 32_767.0 + 32_768.0).round() as u16
      }
      fn run<T, F>(
        device: &cpal::Device,
        config: &StreamConfig,
        producer: Arc<Mutex<AudioState>>,
        conv: F,
      ) -> Option<Stream>
      where
        T: cpal::SizedSample,
        F: Fn(f32) -> T + Send + 'static,
      {
        let channels = producer
          .lock()
          .expect("audio queue lock must not fail")
          .channels;
        device
          .build_output_stream(
            config,
            move |data: &mut [T], _| {
              let mut st =
                producer.lock().expect("audio queue lock must not fail");
              for frame in data.chunks_mut(channels) {
                let v = conv(next_mono(&mut st));
                for s in frame.iter_mut() {
                  *s = v;
                }
              }
            },
            |e| eprintln!("audio error: {e}"),
            None,
          )
          .ok()
      }
      match supported.sample_format() {
        F32 => run::<f32, _>(&device, config, producer.clone(), |v| v),
        I16 => run::<i16, _>(&device, config, producer.clone(), to_i16),
        U16 => run::<u16, _>(&device, config, producer.clone(), to_u16),
        _ => None,
      }
    };
    let stream = build(&config)?;
    stream.play().ok()?;
    eprintln!("(audio on: {channels}ch {rate}Hz)");
    Some(Self { state, _stream: stream })
  }

  /// Queue a frame's samples; drops the oldest past ~1 s of backlog so
  /// a stalled consumer cannot grow memory without bound.
  fn push(&self, samples: &[i16]) {
    let mut st = self.state.lock().expect("audio queue lock must not fail");
    while st.samples.len() > 44_100 {
      st.samples.pop_front();
    }
    st.samples.extend(samples);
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
