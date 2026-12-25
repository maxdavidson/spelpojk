//! Host audio output fed from the APU's per-frame sample drain.
//! Shared by the play frontend: device-rate resample,
//! per-channel mapping, and a queue-depth query for audio-clock pacing.
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, SampleRate, Stream, StreamConfig};

/// Audio backlog target (~2 GB frames of source samples): produce
/// while below it, so output tracks the device clock on any display.
pub const TARGET_FRAMES: usize = 2 * 740;
/// Longest backlog kept, in source frames. Turbo makes sound faster than the
/// device plays it; the game waits for the backlog to drain once turbo ends,
/// so a long one would freeze it.
const MAX_QUEUED_FRAMES: usize = 2 * TARGET_FRAMES;
/// Per-wake production cap: spiral-of-death guard for slow hosts.
pub const MAX_FRAMES_PER_WAKE: u32 = 4;

/// Host audio output fed from the APU's per-frame sample drain.
/// Construction never fails the frontend: no device yields `None` and
/// the game runs silent. Otherwise the stream adapts to the device's
/// own channel count, sample rate (linear resample from the APU's
/// 44.1 kHz stereo), and sample format. Underruns hold the last value.
pub struct AudioOut {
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
  /// When set (paused), the callback emits silence instead of
  /// holding the last value (which would buzz).
  muted: bool,
}

/// Next stereo frame in [-1, 1]: linear interpolation between `prev`
/// and the queue head, holding on underrun. The `f64` position reads
/// as `f32` here; sub-ULP precision there is inaudible.
// `frac` is in [0, 1), so narrowing it to f32 loses nothing audible.
#[allow(clippy::cast_possible_truncation)]
fn next_frame(state: &mut AudioState) -> [f32; 2] {
  while state.frac >= 1.0 {
    state.prev[0] = state.samples.pop_front().unwrap_or(state.prev[0]);
    state.prev[1] = state.samples.pop_front().unwrap_or(state.prev[1]);
    state.frac -= 1.0;
  }
  let cur = [
    state.samples.front().copied().unwrap_or(state.prev[0]),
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
  pub fn new() -> Option<Self> {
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
      muted: false,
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
                // Muted (paused): emit silence. Holding the
                // last value would buzz; still advance so resume is
                // click-free.
                let [l, r] = if st.muted {
                  let _ = next_frame(&mut st);
                  [0.0, 0.0]
                } else {
                  next_frame(&mut st)
                };
                for (i, s) in frame.iter_mut().enumerate() {
                  // Stereo device: L,R. Mono or extra channels get the
                  // downmixed average.
                  let v = match (channels, i) {
                    (1, _) => f32::midpoint(l, r),
                    (_, 0) => l,
                    (_, 1) => r,
                    _ => f32::midpoint(l, r),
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
    Some(Self {
      state,
      _stream: stream,
    })
  }

  /// Mute/unmute the output (mutes while paused).
  ///
  /// # Panics
  ///
  /// Panics if the audio queue lock is poisoned, which only happens after
  /// another thread panicked while holding it.
  pub fn set_muted(&self, muted: bool) {
    self
      .state
      .lock()
      .expect("audio queue lock must not fail")
      .muted = muted;
  }

  /// Pending source frames (L,R pairs) in the resampler queue.
  /// The emulation loop paces itself off this: produce while it runs
  /// low, so output tracks the device clock on any display rate.
  ///
  /// # Panics
  ///
  /// Panics if the audio queue lock is poisoned, which only happens after
  /// another thread panicked while holding it.
  pub fn queued_frames(&self) -> usize {
    self
      .state
      .lock()
      .expect("audio queue lock must not fail")
      .samples
      .len()
      / 2
  }

  /// Queue a frame's samples (L,R interleaved); drops the oldest past
  /// `MAX_QUEUED_FRAMES`.
  ///
  /// # Panics
  ///
  /// Panics if the audio queue lock is poisoned, which only happens after
  /// another thread panicked while holding it.
  pub fn push(&self, samples: &[i16]) {
    let mut st = self.state.lock().expect("audio queue lock must not fail");
    st.samples.extend(samples);
    // Whole L,R pairs, so the channels keep their places.
    let excess = (st.samples.len() / 2).saturating_sub(MAX_QUEUED_FRAMES);
    st.samples.drain(..2 * excess);
  }
}
