//! Portable Game Boy core: CPU, APU, PPU, timer, serial, mappers.
//!
//! # Portability contract
//!
//! This crate never touches platform I/O: no filesystem, no wall clock,
//! no audio/video devices, no environment. Everything a host owns
//! crosses the boundary as data or as an injected trait:
//!
//! - video: [`Engine::completed_frame`] (BGR555 words, read out)
//! - audio: [`Engine::take_audio`] (44.1 kHz stereo `i16`, L,R
//!   interleaved, drained), or [`Engine::audio_buffer`] +
//!   [`Engine::consume_audio`] for allocation-free host-paced reads
//! - input: [`Engine::set_button_pressed`] or [`Engine::set_button_mask`]
//!   (pushed in)
//! - time: [`RealTimeClock`] (injected via [`Engine::set_clock`];
//!   the core default is `FrozenClock`)
//! - persistence: [`Engine::save_battery_bytes`] /
//!   [`Engine::load_battery_bytes`] (plain bytes; files are a
//!   frontend wrapper's job)
//!

mod apu;
mod bus;
mod cartridge;
mod cpu;
mod engine;
mod instr;
mod interrupts;
mod joypad;
mod memory;
mod ppu;
mod serial;
mod time;
mod timer;

#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;

pub use cartridge::{
  CartridgeError, CartridgeHeader, CartridgeTypeError, ColorGameBoy,
  DestinationCodeError, Features, HeaderError, MapperError, MapperState,
  MapperType, RamSizeError, RealTimeClock, RomSizeError, TitleError,
};
pub use cpu::CpuRegs;
pub use engine::{Engine, EngineError, SaveState, SaveStateError, SystemMode};
pub use joypad::Button;
pub use ppu::DMG_GRAY;
