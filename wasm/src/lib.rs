//! WebAssembly bridge over the [`spelpojk`] core for browser frontends.
//!
//! Design notes for the JS side:
//! - The core is panic-free across this API: construction validates the
//!   ROM header and returns an error string instead of panicking.
//! - Video is BGR555 words; use [`Engine::copy_frame_bgr555`] into a
//!   `Uint16Array` over wasm memory, or [`Engine::frame_rgba`] for a
//!   freshly allocated RGBA copy.
//! - Audio is 44.1 kHz stereo `i16` (L,R interleaved) via
//!   [`Engine::take_audio`]; drain it once per emulated frame (~735
//!   frames) into a `ScriptProcessor` or `AudioWorklet`. For steady-state
//!   playback without per-frame allocation, use
//!   [`Engine::audio_frames_available`] + [`Engine::copy_audio_stereo`]
//!   + [`Engine::consume_audio`] instead: one host copy, zero core churn.
//! - Time: the MBC3 RTC defaults to a frozen clock on wasm32 (no OS
//!   clock). Drive it from `performance.now()` with
//!   [`Engine::set_time_seconds`].
//! - Battery RAM travels as plain bytes ([`Engine::save_battery`],
//!   [`Engine::load_battery`]); persistence (`IndexedDB`,
//!   `localStorage`) is the frontend's job.

use wasm_bindgen::prelude::*;

/// Buttons by index: 0 Right, 1 Left, 2 Up, 3 Down, 4 A, 5 B,
/// 6 Select, 7 Start. Out-of-range indices are ignored.
const BUTTONS: [spelpojk::Button; 8] = [
  spelpojk::Button::Right,
  spelpojk::Button::Left,
  spelpojk::Button::Up,
  spelpojk::Button::Down,
  spelpojk::Button::A,
  spelpojk::Button::B,
  spelpojk::Button::Select,
  spelpojk::Button::Start,
];

/// One emulated frame: 154 lines x 456 T-cycles.
const FRAME_CYCLES: u64 = 154 * 456;

/// Host-driven wall clock (seconds in an arbitrary epoch; only
/// differences reach the MBC3 RTC).
struct HostClock {
  now: std::sync::Arc<std::sync::Mutex<u32>>,
}

impl spelpojk::RealTimeClock for HostClock {
  fn current_seconds(&self) -> u32 {
    *self.now.lock().expect("host clock lock must not fail")
  }
}

#[wasm_bindgen]
pub struct Engine {
  inner: spelpojk::Engine,
  time: std::sync::Arc<std::sync::Mutex<u32>>,
}

#[wasm_bindgen]
impl Engine {
  /// Build from raw ROM bytes.
  ///
  /// # Errors
  ///
  /// Returns the header validation failure as a string when the ROM is
  /// not a bootable Game Boy image.
  #[wasm_bindgen(constructor)]
  pub fn new(rom: &[u8]) -> Result<Engine, String> {
    let mut inner =
      spelpojk::Engine::try_new(rom.to_vec()).map_err(|e| e.to_string())?;
    let time = std::sync::Arc::new(std::sync::Mutex::new(0));
    inner.set_clock(Box::new(HostClock { now: time.clone() }));
    Ok(Self { inner, time })
  }

  /// Advance one 60 fps frame.
  pub fn step_frame(&mut self) {
    self.inner.tick_cycles(FRAME_CYCLES);
  }

  /// Copy the 160x144 BGR555 framebuffer into `out` (must hold at
  /// least `23_040` entries). Returns entries written, or 0 when `out`
  /// is too short.
  pub fn copy_frame_bgr555(&self, out: &mut [u16]) -> usize {
    let pixels = &self.inner.framebuffer().pixels;
    if out.len() < pixels.len() {
      return 0;
    }
    out[..pixels.len()].copy_from_slice(pixels);
    pixels.len()
  }

  /// Freshly allocated 160x144 RGBA copy (upload into `ImageData`).
  /// Expands BGR555 the same way the desktop frontend does.
  pub fn frame_rgba(&self) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(160 * 144 * 4);
    for pixel in &self.inner.framebuffer().pixels {
      // 5-bit channels widened exactly; every value fits `u8`.
      let r5 = u8::try_from(pixel & 0x1F).unwrap_or(0x1F);
      let g5 = u8::try_from((pixel >> 5) & 0x1F).unwrap_or(0x1F);
      let b5 = u8::try_from((pixel >> 10) & 0x1F).unwrap_or(0x1F);
      let expand = |c: u8| (c << 3) | (c >> 2);
      rgba.extend_from_slice(&[expand(r5), expand(g5), expand(b5), 0xFF]);
    }
    rgba
  }

  /// Press or release a button by index (see [`BUTTONS`]).
  pub fn set_button(&mut self, button: u8, pressed: bool) {
    if let Some(b) = BUTTONS.get(usize::from(button)) {
      self.inner.set_button_pressed(*b, pressed);
    }
  }

  /// Drain mixed stereo audio (44.1 kHz `i16`, L,R interleaved)
  /// since the last call. Convenience copy; per-frame callers that want
  /// zero core-side churn should use [`Engine::audio_frames_available`]
  /// + [`Engine::copy_audio_stereo`] + [`Engine::consume_audio`].
  pub fn take_audio(&mut self) -> Box<[i16]> {
    self.inner.take_audio()
  }

  /// Pending stereo frames (L,R pairs) not yet consumed.
  pub fn audio_frames_available(&self) -> usize {
    self.inner.audio_frames_available()
  }

  /// Copy up to `out.len() / 2` pending stereo frames (L,R interleaved)
  /// into `out`. Returns frames written. Pair with
  /// [`Engine::consume_audio`]: the JS side copies once (e.g. into an
  /// `AudioWorklet` ring) with no per-call core allocation.
  pub fn copy_audio_stereo(&self, out: &mut [i16]) -> usize {
    let frames = out.len() / 2;
    let buf = self.inner.audio_buffer();
    let n = frames.min(buf.len() / 2);
    out[..n * 2].copy_from_slice(&buf[..n * 2]);
    n
  }

  /// Drop the first `frames` pending stereo frames (saturates).
  /// Call after [`Engine::copy_audio_stereo`] once the host owns the data.
  pub fn consume_audio(&mut self, frames: usize) {
    self.inner.consume_audio(frames);
  }

  /// Advance the host-driven RTC clock (e.g. from `performance.now`).
  /// Pass whole seconds; only differences matter to the MBC3 RTC.
  ///
  /// # Panics
  ///
  /// Panics if the clock mutex is poisoned (only after another thread
  /// panicked while holding it, which never happens in practice).
  pub fn set_time_seconds(&mut self, seconds: u32) {
    *self.time.lock().expect("host clock lock must not fail") = seconds;
  }

  /// Rumble motor state (MBC5 rumble carts only). Poll per frame;
  /// the browser can forward it to `navigator.vibrate`.
  pub fn rumble(&self) -> bool {
    self.inner.rumble()
  }

  /// Cartridge RAM snapshot for persistence, or empty when the game
  /// has no battery.
  pub fn save_battery(&self) -> Box<[u8]> {
    self.inner.save_battery_bytes()
  }

  /// Restore cartridge RAM from a snapshot. Short snapshots zero-pad;
  /// overlong ones truncate.
  pub fn load_battery(&mut self, data: &[u8]) {
    self.inner.load_battery_bytes(data);
  }
}
