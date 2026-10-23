use crate::engine::SaveStateError;
use enum_dispatch::enum_dispatch;
use thiserror::Error;

/// Length of the RTC footer a battery file carries after its RAM: ten
/// little-endian `u32`s (live, then latched, each seconds to day-high) and
/// a little-endian `u64` Unix timestamp. The layout VBA and BGB write, so
/// battery files move between emulators.
pub const RTC_FOOTER_LEN: usize = 48;

mod mbc1;
mod mbc2;
mod mbc3;
mod mbc5;
mod none;

use mbc1::Mbc1;
use mbc2::Mbc2;
use mbc3::Mbc3;
use mbc5::Mbc5;
use none::NoneMapper;

pub use mbc1::Mbc1SaveState;
pub use mbc2::Mbc2SaveState;
pub use mbc2::RAM_LEN as MBC2_RAM_LEN;
pub use mbc3::Mbc3SaveState;
pub use mbc5::Mbc5SaveState;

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

impl MapperType {
  /// Whether the core emulates this mapper. The core builds one for these
  /// types and refuses the rest, so no cartridge can use the others.
  pub fn is_implemented(self) -> bool {
    matches!(
      self,
      Self::None | Self::MBC1 | Self::MBC2 | Self::MBC3 | Self::MBC5
    )
  }
}

/// Live mapper state snapshot for debuggers: effective bank
/// selection as the read paths use it (quirks applied).
#[derive(Clone, Copy, Debug, Default)]
pub struct MapperState {
  /// Switchable-window ROM bank.
  rom_bank: u32,
  /// Selected RAM bank, or `None` when an RTC register is selected
  /// (MBC3) or the cart has no RAM banking.
  ram_bank: Option<u8>,
  /// Cartridge RAM writes enabled.
  ram_enabled: bool,
}

impl MapperState {
  /// Switchable-window ROM bank.
  #[inline]
  pub fn rom_bank(&self) -> u32 {
    self.rom_bank
  }

  /// Selected RAM bank, or `None` when an RTC register is selected (MBC3) or
  /// the cart has no RAM banking.
  #[inline]
  pub fn ram_bank(&self) -> Option<u8> {
    self.ram_bank
  }

  /// Cartridge RAM writes enabled.
  #[inline]
  pub fn ram_enabled(&self) -> bool {
    self.ram_enabled
  }
}

// ---------------------------------------------------------------------------
// Save-state snapshot of mapper registers (for full engine save states).
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum MapperSaveState {
  None,
  Mbc1(Mbc1SaveState),
  Mbc3(Mbc3SaveState),
  Mbc5(Mbc5SaveState),
  // Appended, not inserted: serde encodes variants by position.
  Mbc2(Mbc2SaveState),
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
  fn debug_state(&self, rom: &[u8]) -> MapperState;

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

  /// The clock footer for a battery file, or `None` for a mapper with no
  /// clock. See [`RTC_FOOTER_LEN`].
  fn rtc_footer(&self) -> Option<[u8; RTC_FOOTER_LEN]> {
    None
  }

  /// Restore the clock from a battery file's footer; the elapsed time since
  /// the footer's timestamp is added on the next tick.
  fn load_rtc_footer(&mut self, _footer: &[u8; RTC_FOOTER_LEN]) {}

  /// Check a save state's registers before any are applied. An out-of-range
  /// register is an `Invalid` error that names the field. Mappers whose
  /// registers index something must override this; the default accepts every
  /// value.
  fn check_state(
    &self,
    _state: &MapperSaveState,
  ) -> Result<(), SaveStateError> {
    Ok(())
  }
}

#[enum_dispatch]
pub enum AnyMapper {
  NoneMapper,
  Mbc1,
  Mbc3,
  Mbc5,
  Mbc2,
}

#[derive(Error, Debug)]
pub enum MapperError {
  #[error("Mapper not implemented: {mapper:?}")]
  NotImplemented { mapper: MapperType },
}

impl AnyMapper {
  /// Whether a snapshot's mapper state is this mapper's own kind. Restoring
  /// another mapper's state would drop its registers without a sign.
  pub fn accepts(&self, state: &MapperSaveState) -> bool {
    matches!(
      (self, state),
      (AnyMapper::NoneMapper(_), MapperSaveState::None)
        | (AnyMapper::Mbc1(_), MapperSaveState::Mbc1(_))
        | (AnyMapper::Mbc2(_), MapperSaveState::Mbc2(_))
        | (AnyMapper::Mbc3(_), MapperSaveState::Mbc3(_))
        | (AnyMapper::Mbc5(_), MapperSaveState::Mbc5(_))
    )
  }

  /// Creates a mapper instance for the given mapper type.
  pub fn new(
    mapper_type: MapperType,
    rom: &[u8],
  ) -> Result<AnyMapper, MapperError> {
    match mapper_type {
      MapperType::None => Ok(NoneMapper.into()),
      MapperType::MBC1 => Ok(Mbc1::new(rom).into()),
      MapperType::MBC3 => Ok(Mbc3::default().into()),
      MapperType::MBC5 => Ok(Mbc5::default().into()),
      MapperType::MBC2 => Ok(Mbc2::default().into()),
      mapper => Err(MapperError::NotImplemented { mapper }),
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::test_support::test_rom;

  #[test]
  fn is_implemented_agrees_with_the_mapper_constructor() {
    // Keep this list in step with `MapperType`.
    let all = [
      MapperType::None,
      MapperType::MBC1,
      MapperType::MBC2,
      MapperType::MBC3,
      MapperType::MBC5,
      MapperType::MBC6,
      MapperType::MBC7,
      MapperType::MMM01,
      MapperType::HuC1,
      MapperType::HuC3,
      MapperType::PocketCamera,
      MapperType::BandaiTama5,
    ];
    let rom = test_rom();
    for mapper in all {
      assert_eq!(
        AnyMapper::new(mapper, &rom).is_ok(),
        mapper.is_implemented(),
        "{mapper:?}"
      );
    }
  }
}
