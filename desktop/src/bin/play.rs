//! Playable frontend: window + keyboard + 60 fps pacing + audio.
//!
//! Usage: play <rom>
//! Keys: arrows = directions, Z = A, X = B, Enter = Start,
//! Space = Select, F12 = screenshot (`screenshots/play-NNNN.png`),
//! Esc = quit.
//!
//! The ROM stays outside the repo (see `roms-local/`, gitignored).
//! Battery RAM (<rom>.sav) loads at boot and saves on exit.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::{BufferSize, SampleRate, Stream, StreamConfig};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use minifb::{Key, Scale, Window, WindowOptions};
use spelpojk::Button;
use spelpojk_desktop::{platform, png};

/// One frame = 154 lines x 456 T-cycles. paced to ~60 fps below.
const FRAME_CYCLES: u64 = 154 * 456;
const FPS_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / 60);

/// Host audio output fed from the APU's per-frame sample drain.
/// Construction never fails the frontend: no device yields `None` and
/// the game runs silent. Otherwise the stream adapts to the device's
/// own channel count, sample rate (linear resample from the APU's
/// 44.1 kHz stereo), and sample format. Underruns hold the last value.
struct AudioOut {
  state: Arc<Mutex<AudioState>>,
  _stream: Stream,
}

/// Resampler state: 44.1 kHz stereo source frames (L,R interleaved)
/// plus the fractional position between the last consumed frame (`prev`)
/// and the queue.
struct AudioState {
  samples: VecDeque<i16>,
  prev: [i16; 2],
  frac: f64,
  /// Source frames per output frame: `44_100` / device rate.
  step: f64,
  channels: usize,
}

/// Next stereo frame in [-1, 1]: linear interpolation between `prev`
/// and the queue head, holding on underrun. The `f64` position reads
/// as `f32` here; sub-ULP precision there is inaudible.
fn next_frame(state: &mut AudioState) -> [f32; 2] {
  while state.frac >= 1.0 {
    state.prev[0] = state.samples.pop_front().unwrap_or(state.prev[0]);
    state.prev[1] = state.samples.pop_front().unwrap_or(state.prev[1]);
    state.frac -= 1.0;
  }
  let cur = [
    state.samples.get(0).copied().unwrap_or(state.prev[0]),
    state.samples.get(1).copied().unwrap_or(state.prev[1]),
  ];
  let prev = state.prev;
  let mix = |i: usize| {
    f32::from(prev[i])
      + (f32::from(cur[i]) - f32::from(prev[i])) * state.frac as f32
  };
  let out = [mix(0) / 32_768.0, mix(1) / 32_768.0];
  state.frac += state.step;
  out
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
      prev: [0, 0],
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
                let [l, r] = next_frame(&mut st);
                for (i, s) in frame.iter_mut().enumerate() {
                  // Stereo device: L,R. Mono or extra channels get the
                  // downmixed average.
                  let v = match (channels, i) {
                    (1, _) => (l + r) * 0.5,
                    (_, 0) => l,
                    (_, 1) => r,
                    _ => (l + r) * 0.5,
                  };
                  *s = conv(v);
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
    eprintln!(
      "(audio on: device {channels}ch {rate}Hz <- core 44.1kHz stereo)"
    );
    Some(Self { state, _stream: stream })
  }

  /// Queue a frame's samples (L,R interleaved); drops the oldest past
  /// ~1 s of backlog so a stalled consumer cannot grow memory without
  /// bound.
  fn push(&self, samples: &[i16]) {
    let mut st = self.state.lock().expect("audio queue lock must not fail");
    while st.samples.len() > 2 * 44_100 {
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
  // Host platform: wall clock for the MBC3 RTC, battery RAM from
  // `<rom>.sav` (missing file is a no-op). Persistence saves on exit.
  let mut emu = platform::boot(&rom_path);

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
  let mut rgb = vec![0u8; 160 * 144 * 3];
  let mut shots = 0u32;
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
    // F12: dump the current framebuffer (u32 buffer reused above).
    if window.is_key_pressed(Key::F12, minifb::KeyRepeat::No) {
      std::fs::create_dir_all("screenshots").ok();
      for (i, &p) in buffer.iter().enumerate() {
        rgb[i * 3] = (p >> 16) as u8;
        rgb[i * 3 + 1] = (p >> 8) as u8;
        rgb[i * 3 + 2] = p as u8;
      }
      let path = format!("screenshots/play-{shots:04}.png");
      match png::write_png(&path, 160, 144, &rgb) {
        Ok(()) => eprintln!("wrote {path}"),
        Err(e) => eprintln!("screenshot failed: {e}"),
      }
      shots += 1;
    }

    let elapsed = frame_start.elapsed();
    if elapsed < FPS_INTERVAL {
      std::thread::sleep(FPS_INTERVAL - elapsed);
    }
  }

  platform::save_battery(&emu, &rom_path);
}
