use enum_dispatch::enum_dispatch;
use thiserror::Error;

mod mbc1;
mod mbc3;
mod mbc5;
mod none;

use mbc1::Mbc1;
use mbc3::Mbc3;
use mbc5::Mbc5;
use none::NoneMapper;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapperType {
  None,
  MBC1,
  MBC2,
  MBC3,
  MBC5,
  MBC6,
  MBC7,
  MMM01,
  HuC1,
  HuC3,
  PocketCamera,
  BandaiTama5,
}

/// Live mapper state snapshot for debuggers: effective bank
/// selection as the read paths use it (quirks applied).
#[derive(Clone, Copy, Debug, Default)]
pub struct MapperState {
  /// Switchable-window ROM bank.
  pub rom_bank: u32,
  /// Selected RAM bank, or `None` when an RTC register is selected
  /// (MBC3) or the cart has no RAM banking.
  pub ram_bank: Option<u8>,
  /// Cartridge RAM writes enabled.
  pub ram_enabled: bool,
}

// ---------------------------------------------------------------------------
// Save-state snapshot of mapper registers (for full engine save states).
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Mbc1SaveState {
  pub low_bank: u8,
  pub bank2: u8,
  pub ram_mode: bool,
  pub ram_enabled: bool,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Mbc3SaveState {
  pub rom_bank: u8,
  pub ram_bank: u8,
  pub ram_enabled: bool,
  pub rtc: [u8; 5],
  pub rtc_latched: [u8; 5],
  pub latch_armed: bool,
  pub rtc_base_secs: Option<u32>,
  pub rtc_select: Option<u8>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Mbc5SaveState {
  pub rom_low: u8,
  pub rom_high: bool,
  pub ram_bank: u8,
  pub ram_enabled: bool,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum MapperSaveState {
  None,
  Mbc1(Mbc1SaveState),
  Mbc3(Mbc3SaveState),
  Mbc5(Mbc5SaveState),
}

#[enum_dispatch(AnyMapper)]
pub trait Mapper {
  /// Read from ROM at the given offset (15-bit, 32 KiB window)
  fn read_rom(&self, rom: &[u8], offset: u16) -> u8;

  /// Read from RAM at the given offset (13-bit, 8 KiB window)
  fn read_ram(&self, ram: &[u8], offset: u16) -> u8;

  /// Write to ROM area - updates mapper registers
  fn write_rom(&mut self, offset: u16, value: u8);

  /// Live bank selection snapshot (see [`MapperState`]).
  fn debug_state(&self) -> MapperState;

  /// Write to RAM at the given offset
  fn write_ram(&mut self, ram: &mut [u8], offset: u16, value: u8);

  /// Rumble motor state (MBC5 bit 3 of the RAM-bank register).
  /// Only meaningful on rumble carts; otherwise always false.
  fn rumble(&self) -> bool {
    false
  }

  /// Install the wall clock driving MBC3's RTC. No-op by default.
  fn set_clock(&mut self, _clock: Box<dyn super::RealTimeClock>) {}

  /// Snapshot the mapper's register state for save states.
  fn save_state(&self) -> MapperSaveState;

  /// Restore the mapper's register state from a save state.
  fn load_state(&mut self, state: &MapperSaveState);
}

#[enum_dispatch]
pub enum AnyMapper {
  NoneMapper,
  Mbc1,
  Mbc3,
  Mbc5,
}

#[derive(Error, Debug)]
pub enum MapperError {
  #[error("Mapper not implemented: {mapper:?}")]
  NotImplemented { mapper: MapperType },
}

impl AnyMapper {
  /// Creates a mapper instance for the given mapper type.
  pub fn try_new(mapper_type: MapperType) -> Result<AnyMapper, MapperError> {
    match mapper_type {
      MapperType::None => Ok(NoneMapper.into()),
      MapperType::MBC1 => Ok(Mbc1::default().into()),
      MapperType::MBC3 => Ok(Mbc3::default().into()),
      MapperType::MBC5 => Ok(Mbc5::default().into()),
      mapper => Err(MapperError::NotImplemented { mapper }),
    }
  }
}
