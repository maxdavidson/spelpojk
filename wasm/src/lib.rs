//! WebAssembly bridge over the [`spelpojk`] core for browser frontends.
//!
//! Design notes for the JS side:
//! - The core is panic-free across this API: construction validates the
//!   ROM header and returns a [`WasmError`] (an `Error` in JS) instead of
//!   panicking.
//! - Video is BGR555 words; use [`Engine::copy_completed_frame_bgr555`] into a
//!   `Uint16Array` over wasm memory, or [`Engine::completed_frame_rgba`] for a
//!   freshly allocated RGBA copy.
//! - Audio is 44.1 kHz stereo `i16` (L,R interleaved) via
//!   [`Engine::take_audio`]; drain it once per emulated frame (~735
//!   frames) into a `ScriptProcessor` or `AudioWorklet`. For steady-state
//!   playback without per-frame allocation, use
//!   [`Engine::audio_frames_available`] + [`Engine::copy_audio_stereo`]
//!   + [`Engine::consume_audio`] instead: one host copy, zero core churn.
//! - Time: the MBC3 real-time clock reads the browser's own wall clock via
//!   `Date::now()` (see `JsClock`), so RTC games keep real time with no
//!   frontend involvement.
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

/// Wall clock read straight from JS: the MBC3 real-time clock keeps real
/// time in the browser without the frontend having to drive it.
///
/// `Date::now()` is milliseconds since the UNIX epoch, so this is the web
/// counterpart of the desktop frontend's `SystemClock` — the same
/// wall-clock source, one layer lower. Sampling it on demand rather than
/// on a timer matters: the mapper only asks when the game touches an RTC
/// register, so a suspended tab costs nothing, and there is no interval to
/// drift against the APU.
struct JsClock;

impl spelpojk::RealTimeClock for JsClock {
  // Seconds since the epoch are positive and fit a u32 until 2106.
  #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
  fn current_seconds(&self) -> u32 {
    // The core saturates when subtracting, so a clock that jumps backwards
    // (NTP correction, user changing the date) is treated as no time
    // passing rather than as an underflow.
    (js_sys::Date::now() / 1000.0) as u32
  }
}

#[wasm_bindgen]
pub struct Engine {
  inner: spelpojk::Engine,
}

/// Errors from the wasm API. JavaScript receives them as an `Error` whose
/// message is the `Display` text.
#[derive(Debug, thiserror::Error)]
pub enum WasmError {
  /// The ROM is not a bootable Game Boy image.
  #[error(transparent)]
  Rom(#[from] spelpojk::CartridgeError),
}

impl From<WasmError> for JsValue {
  fn from(err: WasmError) -> Self {
    JsError::new(&err.to_string()).into()
  }
}

#[wasm_bindgen]
impl Engine {
  /// Build from raw ROM bytes.
  ///
  /// # Errors
  ///
  /// Returns [`WasmError::Rom`] when the ROM is not a bootable Game Boy
  /// image.
  #[wasm_bindgen(constructor)]
  pub fn new(rom: &[u8]) -> Result<Engine, WasmError> {
    let mut inner = spelpojk::Engine::try_new(rom.to_vec())?;
    inner.set_clock(Box::new(JsClock));
    Ok(Self { inner })
  }

  /** Advance one 60 fps frame. */
  pub fn step_frame(&mut self) {
    self.inner.tick_cycles(FRAME_CYCLES);
  }

  /// Advance emulation by at least `cycles` T-cycles, and return how many
  /// actually ran.
  ///
  /// The pacing hook: a frontend that measures elapsed wall-clock time and
  /// converts it into master clocks (4 194 304 per second) stays at hardware
  /// speed whatever the display's refresh rate, instead of tying game speed
  /// to `requestAnimationFrame`'s cadence. The core runs whole instructions,
  /// so the returned count can overshoot slightly; a caller carrying the
  /// remainder forward is unaffected.
  ///
  /// `u32` rather than the core's `u64`: it reaches past 1 000 seconds of
  /// emulation, so a frontend that wants more than that calls again rather
  /// than passing a `BigInt` (which the JS side cannot use without conversion
  /// on every call, and it paces the loop once per animation frame).
  pub fn tick_cycles(&mut self, cycles: u32) -> u32 {
    u32::try_from(self.inner.tick_cycles(u64::from(cycles))).unwrap_or(u32::MAX)
  }

  /// Advance until the PPU finishes a frame, or until `max_cycles` elapse.
  /// Returns the T-cycles actually run.
  ///
  /// Use this rather than `tick_cycles` when the goal is to *present*: it
  /// returns at the frame boundary, where the published framebuffer has just
  /// been swapped in as a whole frame, instead of at whatever instant a
  /// wall-clock budget happened to run out.
  ///
  /// The bound is required because there is nothing to wait for when the LCD
  /// is off — the PPU neither renders nor publishes — so waiting for a frame
  /// would never return.
  pub fn tick_to_vblank(&mut self, max_cycles: u32) -> u32 {
    u32::try_from(self.inner.tick_to_vblank(u64::from(max_cycles))).unwrap_or(u32::MAX)
  }

  /// Completed frames since power-on. Advancing by one means a whole new
  /// frame is available to present.
  pub fn frames_completed(&self) -> u32 {
    u32::try_from(self.inner.frames_completed()).unwrap_or(u32::MAX)
  }

  /// Copy the last *complete* frame (160x144 BGR555) into `out` (must hold
  /// at least `23_040` entries). Returns entries written, or 0 when `out` is
  /// too short.
  ///
  /// This is the frame to present. See the module comment on double
  /// buffering: the buffer `tick_cycles` writes to is still being drawn and
  /// holding a half-old, half-new image mid-frame, which is what tears.
  pub fn copy_completed_frame_bgr555(&self, out: &mut [u16]) -> usize {
    let pixels = self.inner.completed_frame();
    if out.len() < pixels.len() {
      return 0;
    }
    out[..pixels.len()].copy_from_slice(pixels);
    pixels.len()
  }

  /// Freshly allocated 160x144 RGBA copy of the last complete frame (upload
  /// into `ImageData`). Expands BGR555 the same way the desktop frontend does.
  pub fn completed_frame_rgba(&self) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(160 * 144 * 4);
    for pixel in self.inner.completed_frame() {
      // 5-bit channels widened exactly; every value fits `u8`.
      let r5 = u8::try_from(pixel & 0x1F).unwrap_or(0x1F);
      let g5 = u8::try_from((pixel >> 5) & 0x1F).unwrap_or(0x1F);
      let b5 = u8::try_from((pixel >> 10) & 0x1F).unwrap_or(0x1F);
      let expand = |c: u8| (c << 3) | (c >> 2);
      rgba.extend_from_slice(&[expand(r5), expand(g5), expand(b5), 0xFF]);
    }
    rgba
  }

  /// Press or release a button by index (see `BUTTONS`).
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

  /// Battery write counter. Flush when it differs from the last flush; it
  /// wraps, so never compare it for order.
  pub fn battery_writes(&self) -> u32 {
    self.inner.battery_writes()
  }
}
