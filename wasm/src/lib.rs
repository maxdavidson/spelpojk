//! WebAssembly bridge over the [`spelpojk_core`] core for browser frontends.
//!
//! Design notes for the JS side:
//! - The core is panic-free across this API: construction validates the
//!   ROM header and throws an `EngineError` (an `Error` with a stable `code`,
//!   see `error.rs`) instead of panicking. A panic that does happen is logged
//!   to `console.error` (see [`start`]).
//! - Video is BGR555 words. [`Engine::completed_frame_ptr`] gives the frame's
//!   place in wasm memory, to read without a copy;
//!   [`Engine::copy_completed_frame_bgr555`] copies it into a `Uint16Array`.
//! - Audio is stereo `i16` (L,R interleaved), at the rate
//!   [`Engine::set_output_rate`] sets (44.1 kHz by default). Read
//!   [`Engine::audio_frames_available`] frames at [`Engine::audio_ptr`], or copy
//!   them with [`Engine::copy_audio_stereo`], and release them with
//!   [`Engine::consume_audio`].
//! - Time: the MBC3 real-time clock reads the browser's own wall clock via
//!   `Date::now()` (see `JsClock`), so RTC games keep real time with no
//!   frontend involvement.
//! - Battery RAM travels as plain bytes ([`Engine::save_battery`],
//!   [`Engine::load_battery`]); persistence (`IndexedDB`,
//!   `localStorage`) is the frontend's job.
//! - Names are Rust `snake_case` here and camelCase in JS, set per item with
//!   `js_name`: wasm-bindgen has no blanket rename.

use spelpojk_core::{
  Button as CoreButton, CartridgeHeader, ColorGameBoy, Features, MapperType,
};
use wasm_bindgen::prelude::*;

mod error;

use error::BridgeError;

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
/// counterpart of the play crate's `SystemClock` — the same
/// wall-clock source, one layer lower. Sampling it on demand rather than
/// on a timer matters: the mapper only asks when the game touches an RTC
/// register, so a suspended tab costs nothing, and there is no interval to
/// drift against the APU.
struct JsClock;

impl spelpojk_core::RealTimeClock for JsClock {
  // Seconds since the epoch are positive and fit a u32 until 2106.
  #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
  fn current_seconds(&self) -> u32 {
    // The core rebases when the clock goes backwards, so a clock that jumps
    // back (NTP correction, user changing the date) does not freeze the RTC
    // until the clock catches up.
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
  inner: spelpojk_core::Engine,
}

#[wasm_bindgen]
impl Engine {
  /// Build from raw ROM bytes.
  ///
  /// # Errors
  ///
  /// Throws an `EngineError` with a `rom.*` code when the ROM is not a bootable
  /// Game Boy image.
  #[wasm_bindgen(constructor)]
  pub fn new(rom: &[u8]) -> Result<Engine, BridgeError> {
    let mut inner = spelpojk_core::Engine::new(rom.to_vec())?;
    inner.set_clock(Box::new(JsClock));
    Ok(Self { inner })
  }

  /// Tell the resampler the clock the host runs the core at, in T-cycles per
  /// second. Clamped to the range a host may use.
  #[wasm_bindgen(js_name = setAudioClock)]
  pub fn set_audio_clock(&mut self, hz: u32) {
    self.inner.set_audio_clock(hz);
  }

  /// The output sample rate, in Hz: the rate the audio device runs at (see
  /// [`Engine::set_output_rate`]).
  #[wasm_bindgen(js_name = setOutputRate)]
  pub fn set_output_rate(&mut self, hz: u32) {
    self.inner.set_output_rate(hz);
  }

  /// Advance emulation by at least `cycles` T-cycles, and return how many
  /// actually ran.
  ///
  /// The pacing hook: a frontend that measures elapsed wall-clock time and
  /// converts it into master clocks (4 194 304 per second) stays at hardware
  /// speed whatever the display's refresh rate, instead of tying game speed
  /// to `requestAnimationFrame`'s cadence. The core runs whole instructions,
  /// and any VRAM DMA the last one started, so the returned count can
  /// overshoot; a caller carrying the remainder forward is unaffected.
  ///
  /// `u32` rather than the core's `u64`: it reaches past 1 000 seconds of
  /// emulation, so a frontend that wants more than that calls again rather
  /// than passing a `BigInt` (which the JS side cannot use without conversion
  /// on every call, and it paces the loop once per animation frame).
  #[wasm_bindgen(js_name = tickCycles)]
  pub fn tick_cycles(&mut self, cycles: u32) -> u32 {
    u32::try_from(self.inner.tick_cycles(u64::from(cycles))).unwrap_or(u32::MAX)
  }

  /// Turn the audio on or off. Off, the core makes no samples, which is faster.
  #[wasm_bindgen(js_name = setAudioEnabled)]
  pub fn set_audio_enabled(&mut self, on: bool) {
    self.inner.set_audio_enabled(on);
  }

  /// Run until the next `VBlank`, or for at most `max` cycles if the LCD is
  /// off. Returns the cycles run.
  #[wasm_bindgen(js_name = tickToVblank)]
  pub fn tick_to_vblank(&mut self, max: u32) -> u32 {
    u32::try_from(self.inner.tick_to_vblank(u64::from(max))).unwrap_or(u32::MAX)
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
  /// This is the frame to present. The buffer `tick_cycles` writes to is
  /// still being drawn, so mid-frame it holds a half-old, half-new image,
  /// which is what tears.
  #[wasm_bindgen(js_name = copyCompletedFrameBgr555)]
  pub fn copy_completed_frame_bgr555(&self, out: &mut [u16]) -> usize {
    let pixels = self.inner.completed_frame();
    if out.len() < pixels.len() {
      return 0;
    }
    out[..pixels.len()].copy_from_slice(pixels);
    pixels.len()
  }

  /// Where the last complete frame (160x144 BGR555) is in wasm memory, as a
  /// byte offset. The page reads it in place, through a view on the module's
  /// memory, so nothing is allocated or copied in: the copy functions'
  /// `&mut [u16]` makes wasm-bindgen allocate a buffer and copy both ways on
  /// every call. Valid until the next call into the engine.
  #[wasm_bindgen(js_name = completedFramePtr)]
  pub fn completed_frame_ptr(&self) -> usize {
    self.inner.completed_frame().as_ptr() as usize
  }

  /// Where the pending stereo frames (L,R interleaved `i16`) are in wasm
  /// memory, as a byte offset: [`Engine::audio_frames_available`] of them.
  /// Read in place, as [`Engine::completed_frame_ptr`], then release them with
  /// [`Engine::consume_audio`]. Valid until the next call into the engine.
  #[wasm_bindgen(js_name = audioPtr)]
  pub fn audio_ptr(&mut self) -> usize {
    self.inner.audio_buffer().as_ptr() as usize
  }

  /// Set every button from a mask: bit `1 << button` is held while set, for
  /// each `Button` value. This replaces the whole state, so a button left out
  /// is released. Bits above the eighth are ignored.
  #[wasm_bindgen(js_name = setButtonMask)]
  pub fn set_button_mask(&mut self, mask: u8) {
    let mut held = 0;
    for button in Button::ALL {
      if mask & (1 << (button as u8)) != 0 {
        held |= 1 << button.core().bit();
      }
    }
    self.inner.set_button_mask(held);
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

  /// The whole machine as bytes, to resume exactly where it stopped: CPU,
  /// memory, the picture in progress, sound, and the cartridge's RAM and
  /// registers. The format is the core's own, so bytes load only into the build
  /// that wrote them.
  ///
  /// # Errors
  ///
  /// Throws an `EngineError` with a `save.*` code when the state cannot be
  /// encoded.
  #[wasm_bindgen(js_name = saveState)]
  pub fn save_state(&self) -> Result<Box<[u8]>, BridgeError> {
    let mut out = Vec::new();
    self.inner.save_state().save_into(&mut out)?;
    Ok(out.into_boxed_slice())
  }

  /// Restore a machine written by [`Engine::save_state`].
  ///
  /// # Errors
  ///
  /// Throws an `EngineError` with a `save.*` code when the bytes are not a save
  /// state, were written by an incompatible build, or were taken from another
  /// game.
  #[wasm_bindgen(js_name = loadState)]
  pub fn load_state(&mut self, data: &[u8]) -> Result<(), BridgeError> {
    let state = spelpojk_core::SaveState::load_from_bytes(data)?;
    self.inner.load_state(state).map_err(BridgeError::from)
  }
}

/// What a ROM's header says, for the library. Read without starting a game.
/// A ROM that `Engine::new` would refuse has no `CartridgeInfo`:
/// [`inspect_rom`] throws the same error instead.
#[wasm_bindgen]
pub struct CartridgeInfo {
  title: String,
  color: &'static str,
  mapper: &'static str,
  rom_bytes: u32,
  ram_bytes: u32,
  features: Features,
}

#[wasm_bindgen]
impl CartridgeInfo {
  /// The title printed in the header, without its padding.
  #[wasm_bindgen(getter)]
  pub fn title(&self) -> String {
    self.title.clone()
  }

  /// `dmg` for the original Game Boy only, `cgb` for a Game Boy Color game that
  /// also runs on the original, or `cgb-only`.
  #[wasm_bindgen(getter)]
  pub fn color(&self) -> String {
    self.color.to_owned()
  }

  /// The memory controller, as its usual name: `ROM`, `MBC1`, `MBC5`, ...
  #[wasm_bindgen(getter)]
  pub fn mapper(&self) -> String {
    self.mapper.to_owned()
  }

  #[wasm_bindgen(getter, js_name = romBytes)]
  pub fn rom_bytes(&self) -> u32 {
    self.rom_bytes
  }

  /// Cartridge RAM in bytes. An MBC2 counts its 512 cells, which sit on the
  /// chip rather than in an external RAM.
  #[wasm_bindgen(getter, js_name = ramBytes)]
  pub fn ram_bytes(&self) -> u32 {
    self.ram_bytes
  }

  /// The save lives in the cartridge's battery-backed RAM.
  #[wasm_bindgen(getter)]
  pub fn battery(&self) -> bool {
    self.features.contains(Features::BATTERY)
  }

  /// The cartridge has a real-time clock.
  #[wasm_bindgen(getter)]
  pub fn rtc(&self) -> bool {
    self.features.contains(Features::RTC)
  }

  /// The cartridge has a rumble motor.
  #[wasm_bindgen(getter)]
  pub fn rumble(&self) -> bool {
    self.features.contains(Features::RUMBLE)
  }
}

/// Read a ROM's header.
///
/// # Errors
///
/// Throws an `EngineError` with a `rom.*` code when `new` would refuse the
/// bytes: too short, a bad header checksum, a size that does not match the
/// header, an unknown header code, or a mapper the core does not implement.
#[wasm_bindgen(js_name = inspectRom)]
pub fn inspect_rom(rom: &[u8]) -> Result<CartridgeInfo, BridgeError> {
  let header = CartridgeHeader::new(rom)?;
  let layout = header.layout()?;
  let color = match header.cgb() {
    ColorGameBoy::NotSupported => "dmg",
    ColorGameBoy::Supported => "cgb",
    ColorGameBoy::Required => "cgb-only",
  };
  Ok(CartridgeInfo {
    title: header.title().map(str::to_owned).unwrap_or_default(),
    color,
    mapper: mapper_name(layout.mapper),
    rom_bytes: u32::try_from(rom.len()).unwrap_or(u32::MAX),
    ram_bytes: u32::try_from(layout.ram_len).unwrap_or(u32::MAX),
    features: layout.features,
  })
}

fn mapper_name(mapper: MapperType) -> &'static str {
  match mapper {
    MapperType::None => "ROM",
    MapperType::MBC1 => "MBC1",
    MapperType::MBC2 => "MBC2",
    MapperType::MBC3 => "MBC3",
    MapperType::MBC5 => "MBC5",
    MapperType::MBC6 => "MBC6",
    MapperType::MBC7 => "MBC7",
    MapperType::MMM01 => "MMM01",
    MapperType::HuC1 => "HuC1",
    MapperType::HuC3 => "HuC3",
    MapperType::PocketCamera => "Camera",
    MapperType::BandaiTama5 => "TAMA5",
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
