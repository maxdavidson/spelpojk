//! WebAssembly bridge over the [`spelpojk`] core for browser frontends.
//!
//! Design notes for the JS side:
//! - The core is panic-free across this API: construction validates the
//!   ROM header and throws an `Error` (carrying the core's
//!   [`spelpojk::EngineError`] message) instead of panicking. A panic that
//!   does happen is logged to `console.error` (see [`start`]).
//! - Video is BGR555 words. [`Engine::copy_completed_frame_bgr555`] copies the
//!   frame into a `Uint16Array`; wasm-bindgen copies that array into wasm
//!   memory and back on each call.
//! - Audio is 44.1 kHz stereo `i16` (L,R interleaved). Drain it once per
//!   emulated frame with [`Engine::audio_frames_available`],
//!   [`Engine::copy_audio_stereo`] and [`Engine::consume_audio`].
//! - Time: the MBC3 real-time clock reads the browser's own wall clock via
//!   `Date::now()` (see `JsClock`), so RTC games keep real time with no
//!   frontend involvement.
//! - Battery RAM travels as plain bytes ([`Engine::save_battery`],
//!   [`Engine::load_battery`]); persistence (`IndexedDB`,
//!   `localStorage`) is the frontend's job.
//! - Names are Rust `snake_case` here and camelCase in JS, set per item with
//!   `js_name`: wasm-bindgen has no blanket rename.

use spelpojk::Button as CoreButton;
use wasm_bindgen::prelude::*;

/// A Game Boy button. Its value, counted from `Right` = 0 in declaration order,
/// is the bit a button mask uses for it, so the page sets bit `button` to hold
/// it.
#[wasm_bindgen]
#[derive(Clone, Copy)]
pub enum Button {
  Right,
  Left,
  Up,
  Down,
  A,
  B,
  Select,
  Start,
}

impl Button {
  /// Every button, in value order.
  const ALL: [Self; 8] = [
    Self::Right,
    Self::Left,
    Self::Up,
    Self::Down,
    Self::A,
    Self::B,
    Self::Select,
    Self::Start,
  ];

  /// The core's button for this one.
  fn core(self) -> CoreButton {
    match self {
      Self::Right => CoreButton::Right,
      Self::Left => CoreButton::Left,
      Self::Up => CoreButton::Up,
      Self::Down => CoreButton::Down,
      Self::A => CoreButton::A,
      Self::B => CoreButton::B,
      Self::Select => CoreButton::Select,
      Self::Start => CoreButton::Start,
    }
  }
}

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

/// Runs when the module is instantiated: routes panics to `console.error`.
/// Without it a panic reaches JS as an opaque `unreachable` trap.
#[wasm_bindgen(start)]
pub fn start() {
  console_error_panic_hook::set_once();
}

#[wasm_bindgen]
pub struct Engine {
  inner: spelpojk::Engine,
}

#[wasm_bindgen]
impl Engine {
  /// Build from raw ROM bytes.
  ///
  /// # Errors
  ///
  /// Throws an `Error` carrying the core's [`spelpojk::EngineError`] message
  /// when the ROM is not a bootable Game Boy image.
  #[wasm_bindgen(constructor)]
  pub fn new(rom: &[u8]) -> Result<Engine, JsError> {
    let mut inner = spelpojk::Engine::new(rom.to_vec())
      .map_err(|e| JsError::new(&e.to_string()))?;
    inner.set_clock(Box::new(JsClock));
    Ok(Self { inner })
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
  #[wasm_bindgen(js_name = tickCycles)]
  pub fn tick_cycles(&mut self, cycles: u32) -> u32 {
    u32::try_from(self.inner.tick_cycles(u64::from(cycles))).unwrap_or(u32::MAX)
  }

  /// Completed frames since power-on. Advancing by one means a whole new
  /// frame is available to present.
  #[wasm_bindgen(js_name = framesCompleted)]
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
  #[wasm_bindgen(js_name = copyCompletedFrameBgr555)]
  pub fn copy_completed_frame_bgr555(&self, out: &mut [u16]) -> usize {
    let pixels = self.inner.completed_frame();
    if out.len() < pixels.len() {
      return 0;
    }
    out[..pixels.len()].copy_from_slice(pixels);
    pixels.len()
  }

  /// Set every button from a mask: bit `1 << button` is held while set, for
  /// each `Button` value. This replaces the whole state, so a button left out
  /// is released. Bits above the eighth are ignored.
  #[wasm_bindgen(js_name = setButtonMask)]
  pub fn set_button_mask(&mut self, mask: u8) {
    for button in Button::ALL {
      let pressed = (mask & (1 << (button as u8))) != 0;
      self.inner.set_button_pressed(button.core(), pressed);
    }
  }

  /// Pending stereo frames (L,R pairs) not yet consumed.
  #[wasm_bindgen(js_name = audioFramesAvailable)]
  pub fn audio_frames_available(&mut self) -> usize {
    self.inner.audio_frames_available()
  }

  /// Copy up to `out.len() / 2` pending stereo frames (L,R interleaved)
  /// into `out`. Returns frames written. Pair with
  /// [`Engine::consume_audio`]: the JS side copies once (e.g. into an
  /// `AudioWorklet` ring) with no per-call core allocation.
  #[wasm_bindgen(js_name = copyAudioStereo)]
  pub fn copy_audio_stereo(&mut self, out: &mut [i16]) -> usize {
    let frames = out.len() / 2;
    let buf = self.inner.audio_buffer();
    let n = frames.min(buf.len() / 2);
    out[..n * 2].copy_from_slice(&buf[..n * 2]);
    n
  }

  /// Drop the first `frames` pending stereo frames (saturates).
  /// Call after [`Engine::copy_audio_stereo`] once the host owns the data.
  #[wasm_bindgen(js_name = consumeAudio)]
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
  #[wasm_bindgen(js_name = saveBattery)]
  pub fn save_battery(&self) -> Box<[u8]> {
    self.inner.save_battery_bytes()
  }

  /// Restore cartridge RAM from a snapshot. Short snapshots zero-pad;
  /// overlong ones truncate.
  #[wasm_bindgen(js_name = loadBattery)]
  pub fn load_battery(&mut self, data: &[u8]) {
    self.inner.load_battery_bytes(data);
  }

  /// Battery write counter. Flush when it differs from the last flush; it
  /// wraps, so never compare it for order.
  #[wasm_bindgen(js_name = batteryWrites)]
  pub fn battery_writes(&self) -> u32 {
    self.inner.battery_writes()
  }
}

#[cfg(all(test, target_arch = "wasm32"))]
mod tests {
  use super::Engine;
  use wasm_bindgen_test::wasm_bindgen_test;

  const ROM: &[u8] = include_bytes!("../../core/tests/roms/dmg-acid2.gb");

  #[wasm_bindgen_test]
  fn the_mask_sets_every_button_and_releases_the_rest() {
    let mut engine = Engine::new(ROM).unwrap();
    // P1 select lines (bits 5-4, active low): 0x20 reads the d-pad, 0x10 the
    // action buttons. The low nibble reads 0 for a held button.
    engine.inner.write(0xFF00, 0x20);
    engine.set_button_mask(0b0000_0001); // Right
    assert_eq!(engine.inner.read(0xFF00) & 0x0F, 0x0E);
    engine.set_button_mask(0);
    assert_eq!(engine.inner.read(0xFF00) & 0x0F, 0x0F);
    engine.inner.write(0xFF00, 0x10);
    engine.set_button_mask((1 << 7) | (1 << 4)); // Start and A
    assert_eq!(engine.inner.read(0xFF00) & 0x0F, 0x06);
  }
}
