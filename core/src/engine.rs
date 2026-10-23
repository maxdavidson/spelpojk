//! The engine: owns the devices, runs the tick loops, and is the host-facing API.

use std::fmt::Write as _;

use thiserror::Error;

use crate::apu::ApuSaveState;
use crate::cartridge::CartridgeSaveState;
use crate::cpu::CpuSaveState;
use crate::joypad::JoypadSaveState;
use crate::memory::MemorySaveState;
use crate::ppu::PpuSaveState;
use crate::serial::SerialSaveState;
use crate::timer::TimerSaveState;

use crate::apu::APU;
use crate::bus::Bus;
use crate::cartridge::Cartridge;
use crate::cartridge::CartridgeHeader;
use crate::cartridge::{
  CartridgeError, ColorGameBoy, HeaderError, MapperState, RealTimeClock,
};
use crate::cpu::CPU;
use crate::cpu::CpuRegs;
use crate::joypad::Button;
use crate::joypad::Joypad;
use crate::memory::Memory;
use crate::ppu::PPU;
use crate::serial::Serial;
use crate::timer::Timer;
use std::borrow::Cow;

mod save;
#[cfg(test)]
mod tests;
mod tick;

pub use save::{SaveState, SaveStateError};

/// Errors from building an [`Engine`].
#[derive(Debug, Error)]
pub enum EngineError {
  /// The ROM is not a bootable Game Boy image.
  #[error(transparent)]
  Rom(#[from] CartridgeError),
}

pub struct Engine {
  cpu: CPU,
  ppu: PPU,
  joypad: Joypad,
  apu: APU,
  timer: Timer,
  serial: Serial,
  cartridge: Cartridge,
  mem: Memory,
  mode: SystemMode,
}

/// Which hardware the engine behaves as: chosen from the ROM header's CGB
/// flag by [`Engine::new`], or forced by [`Engine::new_in_mode`].
#[derive(
  Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize,
)]
pub enum SystemMode {
  Dmg,
  Cgb,
}

/// Snapshot of CPU registers (see [`Engine::cpu_regs`]).
impl Engine {
  /// Builds an engine from a ROM image, as the hardware the ROM header asks
  /// for: CGB if its CGB flag says the game supports it, DMG otherwise.
  ///
  /// # Errors
  ///
  /// Returns [`EngineError::Rom`] when the ROM has no valid header.
  pub fn new(rom: impl Into<Cow<'static, [u8]>>) -> Result<Self, EngineError> {
    let cartridge = Cartridge::new(rom)?;
    let header = cartridge.header().map_err(CartridgeError::from)?;
    let mode = match header.cgb() {
      ColorGameBoy::NotSupported => SystemMode::Dmg,
      ColorGameBoy::Supported | ColorGameBoy::Required => SystemMode::Cgb,
    };
    Ok(Self::with_cartridge(cartridge, mode))
  }

  /// Builds an engine from a ROM image as the given hardware, whatever the
  /// header says.
  ///
  /// # Errors
  ///
  /// Returns [`EngineError::Rom`] when the ROM has no valid header.
  pub fn new_in_mode(
    rom: impl Into<Cow<'static, [u8]>>,
    mode: SystemMode,
  ) -> Result<Self, EngineError> {
    Ok(Self::with_cartridge(Cartridge::new(rom)?, mode))
  }

  fn with_cartridge(cartridge: Cartridge, mode: SystemMode) -> Self {
    let mut mem = Memory::new_in_mode(mode);
    if mode == SystemMode::Dmg {
      mem.load_boot_logo(cartridge.logo());
    }
    Self {
      cpu: CPU::new_in_mode(mode),
      ppu: PPU::new(),
      joypad: Joypad::new(),
      apu: APU::post_boot(mode),
      timer: Timer::new_in_mode(mode),
      serial: Serial::new_in_mode(mode),
      cartridge,
      mem,
      mode,
    }
  }

  /// The hardware mode this engine behaves as.
  pub fn mode(&self) -> SystemMode {
    self.mode
  }

  /// Snapshot of CPU registers for debuggers (read-only, no side
  /// effects).
  pub fn cpu_regs(&self) -> CpuRegs {
    self.cpu.regs()
  }

  /// The cartridge header. Never fails for an engine built by
  /// [`Engine::new`], which validates the header before building.
  ///
  /// # Errors
  ///
  /// Returns [`HeaderError`] when the header does not parse.
  pub fn header(&self) -> Result<CartridgeHeader<'_>, HeaderError> {
    self.cartridge.header()
  }

  /// Install the wall clock driving MBC3's RTC (hosts with their own
  /// time source; a no-op for mappers without an RTC).
  pub fn set_clock(&mut self, clock: Box<dyn RealTimeClock>) {
    self.cartridge.set_clock(clock);
  }

  /// Tell the resampler the clock the host runs the core at, in T-cycles per
  /// second. Audio stays at 44.1 kHz per second of the host's time, so the
  /// host can speed the game up or slow it down a little without the audio
  /// buffer filling or draining.
  pub fn set_audio_clock(&mut self, hz: u32) {
    self.apu.set_clock_hz(hz);
  }

  /// Set the output sample rate, in Hz: the rate the host's audio device runs
  /// at. Samples come out at this rate per second of the host's time.
  pub fn set_output_rate(&mut self, hz: u32) {
    self.apu.set_rate_hz(hz);
  }

  /// Turn the audio on or off. Off, the core runs the same instructions and
  /// timers but makes no samples, which is faster.
  pub fn set_audio_enabled(&mut self, on: bool) {
    self.apu.set_audio_enabled(on);
  }

  pub fn take_serial(&mut self) -> Box<[u8]> {
    let mut out = Vec::new();
    self.serial.take_output_into(&mut out);
    out.into()
  }

  /// Drain mixed stereo audio (44.1 kHz `i16`, L,R interleaved)
  /// accumulated since the last call. Frontends call this once per frame
  /// (~735 frames).
  pub fn take_audio(&mut self) -> Box<[i16]> {
    self.apu.take_samples().into()
  }

  /// Borrow pending stereo audio (L,R interleaved) without draining.
  /// Copy out what is needed, then release with
  /// [`Engine::consume_audio`]. Steady-state cost is one host copy and
  /// no core allocation (the APU buffer persists and is bounded).
  pub fn audio_buffer(&mut self) -> &[i16] {
    self.apu.audio_buffer()
  }

  /// Pending stereo frames (pairs) in [`Engine::audio_buffer`].
  pub fn audio_frames_available(&mut self) -> usize {
    self.apu.audio_buffer().len() / 2
  }

  /// Drop the first `frames` pending stereo frames (saturates).
  /// Pairs with [`Engine::audio_buffer`].
  pub fn consume_audio(&mut self, frames: usize) {
    self.apu.consume_samples(frames);
  }

  /// The buffer the PPU is still drawing into, as BGR555 words. Mid-frame it
  /// holds a vertical split of the new frame over the tail of the previous
  /// one, so hosts present [`Engine::completed_frame`] instead. Crate tests
  /// read it to inspect a frame before it completes.
  #[cfg(test)]
  pub(crate) fn back_buffer(&self) -> &[u16] {
    self.ppu.back_buffer()
  }

  /// The last complete frame, as BGR555 words (160x144, row-major).
  ///
  /// **This is the buffer hosts present.** It only changes at a frame
  /// boundary, so reading it at any instant yields one whole frame.
  ///
  /// The buffer the PPU is still drawing into does not have that guarantee:
  /// mid-frame it holds a vertical split of the new frame over the tail of
  /// the previous one. Anything that blits that buffer can tear.
  pub fn completed_frame(&self) -> &[u16] {
    self.ppu.completed_frame()
  }

  /// Completed frames since power-on. One advance means a new whole frame
  /// is in [`Engine::completed_frame`].
  pub fn frames_completed(&self) -> u64 {
    self.ppu.vblanks()
  }

  /// Host input: press or release a joypad button.
  pub fn set_button_pressed(&mut self, button: Button, pressed: bool) {
    self.joypad.set_pressed(button, pressed, &mut self.mem);
  }

  /// Host input: the whole held set at once, with each held button's
  /// [`Button::bit`] set. Replaces every button's state.
  pub fn set_button_mask(&mut self, held: u8) {
    self.joypad.set_mask(held, &mut self.mem);
  }

  /// Host write to any address: routed through the bus so device
  /// side effects (mapper regs, APU, timer, joypad select) apply,
  /// exactly as for CPU writes.
  pub fn write(&mut self, address: u16, value: u8) {
    Bus::from(self).write(address, value);
  }

  /// Cartridge RAM snapshot for hosts that persist it themselves
  /// (browser storage, save-state slots, files). Empty without a
  /// battery. For an MBC3 cart with a clock, the RAM is followed by the
  /// 48-byte RTC footer. Filesystem-free: the portable path every frontend uses.
  /// File-backed wrappers live in the play crate's `platform` module.
  pub fn save_battery_bytes(&self) -> Box<[u8]> {
    if self.cartridge.has_battery() {
      self.cartridge.battery_bytes().into()
    } else {
      Vec::new().into()
    }
  }

  /// Restore cartridge RAM from a snapshot. Short snapshots zero-pad
  /// the remainder; overlong ones truncate. No-op without a battery.
  pub fn load_battery_bytes(&mut self, data: &[u8]) {
    if self.cartridge.has_battery() {
      self.cartridge.load_ram(data);
    }
  }

  /// Count of writes that may have changed battery RAM, so a host can skip
  /// flushing when nothing moved: flush when this differs from its last
  /// flush. Counts writes to the cartridge RAM window and RAM restores, and
  /// can over-count. It wraps, so compare for inequality only.
  pub fn battery_writes(&self) -> u32 {
    self.cartridge.battery_writes()
  }

  /// Rumble motor state (MBC5 rumble carts only). Frontends poll
  /// this per frame and drive host haptics.
  pub fn rumble(&self) -> bool {
    self.cartridge.rumble()
  }

  /// Magic breakpoints hit so far. `ld b,b` is a no-op real code never
  /// emits, so test suites use it to say "the run is over, read the
  /// registers". Reported rather than acted on: the core holds no
  /// opinion about what the registers mean.
  pub fn debug_magic_breakpoints(&self) -> u64 {
    self.cpu.magic()
  }

  /// Live mapper bank selection for debuggers (see [`MapperState`]).
  pub fn debug_mapper(&self) -> MapperState {
    self.cartridge.debug_state()
  }

  /// Read memory as a host or debugger sees it: the bus map, without the CPU's
  /// access locks (OAM DMA and the PPU's OAM and VRAM locks).
  pub fn read(&mut self, address: u16) -> u8 {
    Bus::from(self).read_unlocked(address)
  }
}

/// The CPU's view of the machine, over an engine's devices. The scheduler
/// builds its bus from the fields instead, since it holds the CPU and PPU
/// at the same time.
impl<'a> From<&'a mut Engine> for Bus<'a> {
  fn from(engine: &'a mut Engine) -> Self {
    let Engine {
      joypad,
      apu,
      timer,
      serial,
      cartridge,
      mem,
      ..
    } = engine;
    Bus::new(joypad, apu, timer, serial, cartridge, mem)
  }
}
