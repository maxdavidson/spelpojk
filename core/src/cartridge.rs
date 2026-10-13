use crate::engine::SaveStateError;
use std::{borrow::Cow, debug_assert_matches};

use thiserror::Error;

mod features;
mod header;
mod mapper;

pub use features::*;
pub use header::*;
pub use mapper::*;

/// Unified error type for cartridge operations
#[derive(Error, Debug)]
pub enum CartridgeError {
  #[error(transparent)]
  Header(#[from] HeaderError),

  #[error(transparent)]
  RomSize(#[from] RomSizeError),

  #[error(transparent)]
  RamSize(#[from] RamSizeError),

  #[error(transparent)]
  CartridgeType(#[from] CartridgeTypeError),

  #[error(transparent)]
  Mapper(#[from] MapperError),
}

pub struct Cartridge {
  rom: Cow<'static, [u8]>,
  ram: Box<[u8]>,
  mapper: AnyMapper,
  /// Bumped on every write to the RAM window and every restore of RAM. See
  /// [`Cartridge::battery_writes`].
  battery_writes: u32,
}

impl Cartridge {
  pub fn try_new(
    rom: impl Into<Cow<'static, [u8]>>,
  ) -> Result<Self, CartridgeError> {
    let rom = rom.into();
    let header = CartridgeHeader::try_new(&rom)?;
    let ram = vec![0u8; RAM_BANK_SIZE * header.ram_banks()?].into_boxed_slice();
    let mapper = AnyMapper::try_new(header.mapper_type()?)?;

    Ok(Self {
      rom,
      ram,
      mapper,
      battery_writes: 0,
    })
  }
}

impl Cartridge {
  pub fn header(&self) -> CartridgeHeader<'_> {
    CartridgeHeader::try_new(&self.rom)
      .expect("Failed to parse cartridge header")
  }

  /// Whether the header declares battery-backed RAM.
  pub fn has_battery(&self) -> bool {
    self
      .header()
      .features()
      .is_ok_and(|f| f.contains(Features::BATTERY))
  }

  pub fn read_rom(&self, address: u16) -> u8 {
    debug_assert_matches!(
      address,
      0x0000..=0x7FFF,
      "Invalid cartridge ROM address: 0x{address:04X}"
    );

    // ROM: 0x0000-0x7FFF (mask to 32 KiB)
    let offset = address & 0x7FFF;
    self.mapper.read_rom(&self.rom, offset)
  }

  pub fn read_ram(&self, address: u16) -> u8 {
    debug_assert_matches!(
      address,
      0xA000..=0xBFFF,
      "Invalid cartridge RAM address: 0x{address:04X}"
    );

    // RAM: 0xA000-0xBFFF (mask to 8 KiB)
    let offset = address & 0x1FFF;
    self.mapper.read_ram(&self.ram, offset)
  }

  pub fn write_rom(&mut self, address: u16, value: u8) {
    debug_assert_matches!(
      address,
      0x0000..=0x7FFF,
      "Invalid cartridge ROM address: 0x{address:04X}"
    );

    // ROM: 0x0000-0x7FFF (mask to 32 KiB)
    let offset = address & 0x7FFF;
    self.mapper.write_rom(offset, value);
  }

  pub fn write_ram(&mut self, address: u16, value: u8) {
    debug_assert_matches!(
      address,
      0xA000..=0xBFFF,
      "Invalid cartridge RAM address: 0x{address:04X}"
    );

    // RAM: 0xA000-0xBFFF (mask to 8 KiB)
    let offset = address & 0x1FFF;
    self.battery_writes = self.battery_writes.wrapping_add(1);
    self.mapper.write_ram(&mut self.ram, offset, value);
  }

  /// Count of writes that may have changed battery RAM or the clock. It
  /// counts every write to the RAM window, even ones the mapper ignores, so
  /// it can over-count but never misses a change. It wraps: compare for
  /// inequality only.
  pub fn battery_writes(&self) -> u32 {
    self.battery_writes
  }

  /// Battery file contents: the RAM, then the mapper's clock footer if it
  /// has one (see [`RTC_FOOTER_LEN`]).
  pub fn battery_bytes(&self) -> Vec<u8> {
    let mut out = self.ram.to_vec();
    if let Some(footer) = self.mapper.rtc_footer() {
      out.extend_from_slice(&footer);
    }
    out
  }

  /// Restore cartridge RAM from a battery file (truncates or zero-pads to
  /// fit). A file exactly one footer longer than the RAM also restores the
  /// clock.
  pub fn load_ram(&mut self, data: &[u8]) {
    self.battery_writes = self.battery_writes.wrapping_add(1);
    let ram_len = self.ram.len();
    let ram = if data.len() == ram_len + RTC_FOOTER_LEN {
      let (ram, footer) = data.split_at(ram_len);
      if let Ok(footer) = <&[u8; RTC_FOOTER_LEN]>::try_from(footer) {
        self.mapper.load_rtc_footer(footer);
      }
      ram
    } else {
      data
    };
    let n = ram.len().min(ram_len);
    self.ram[..n].copy_from_slice(&ram[..n]);
    // A short file zero-fills the rest, as the docs promise.
    self.ram[n..].fill(0);
  }

  /// Rumble motor state: true only on RUMBLE-header carts whose mapper
  /// currently drives the motor bit. Frontends decide what to do with it.
  pub fn rumble(&self) -> bool {
    self
      .header()
      .features()
      .is_ok_and(|f| f.contains(Features::RUMBLE))
      && self.mapper.rumble()
  }

  /// Live mapper bank selection for debuggers (see [`MapperState`]).
  pub fn debug_state(&self) -> MapperState {
    self.mapper.debug_state(&self.rom)
  }

  /// Install the wall clock driving MBC3's RTC (hosts with their own
  /// time source; a no-op for mappers without an RTC).
  pub fn set_clock(&mut self, clock: Box<dyn RealTimeClock>) {
    self.mapper.set_clock(clock);
  }
}

impl Cartridge {
  /// Battery RAM contents. Borrowed, so a snapshot copies it rather than
  /// taking ownership of the live array.
  pub(crate) fn ram(&self) -> &[u8] {
    &self.ram
  }

  /// Snapshot of battery RAM and the mapper registers. The live mapper state
  /// is tagged by which mapper implements it; only the active one is `Some`.
  pub(crate) fn snapshot(&self) -> CartridgeSaveState {
    let (mbc1, mbc3, mbc5) = match self.mapper.save_state() {
      MapperSaveState::None => (None, None, None),
      MapperSaveState::Mbc1(s) => (Some(s), None, None),
      MapperSaveState::Mbc3(s) => (None, Some(s), None),
      MapperSaveState::Mbc5(s) => (None, None, Some(s)),
    };
    CartridgeSaveState {
      ram: self.ram().into(),
      mbc1,
      mbc3,
      mbc5,
    }
  }

  /// Check a snapshot's mapper registers before any are applied. RAM is not
  /// checked: [`Cartridge::restore`] resizes it to this cartridge's size.
  pub(crate) fn check_snapshot(&self, state: &CartridgeSaveState) -> Result<(), SaveStateError> {
    self.mapper.check_state(&MapperSaveState::from(state))
  }

  /// Restore a snapshot taken by [`Cartridge::snapshot`].
  pub(crate) fn restore_snapshot(&mut self, state: &CartridgeSaveState) {
    let mapper = MapperSaveState::from(state);
    self.restore(&state.ram, &mapper);
  }

  /// Restore battery RAM and the mapper registers.
  ///
  /// A `ram` that is not exactly this cartridge's size is resized rather
  /// than rejected, so a snapshot taken under a different RAM
  /// configuration still restores as much as this cartridge can hold and
  /// zero-pads the rest.
  pub(crate) fn restore(&mut self, ram: &[u8], mapper: &MapperSaveState) {
    self.battery_writes = self.battery_writes.wrapping_add(1);
    if ram.len() == self.ram.len() {
      self.ram.copy_from_slice(ram);
    } else {
      let mut resized = vec![0u8; self.ram.len()];
      let copy = ram.len().min(resized.len());
      resized[..copy].copy_from_slice(&ram[..copy]);
      self.ram = resized.into_boxed_slice();
    }
    self.mapper.load_state(mapper);
  }
}

/// Cartridge save state: raw RAM plus the mapper register snapshot.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct CartridgeSaveState {
  ram: Box<[u8]>,
  mbc1: Option<Mbc1SaveState>,
  mbc3: Option<Mbc3SaveState>,
  mbc5: Option<Mbc5SaveState>,
}

/// The tagged mapper state carried by a cartridge snapshot: exactly one of
/// the three mapper variants is `Some`, whichever mapper the cartridge was
/// using when the snapshot was taken.
impl From<&CartridgeSaveState> for MapperSaveState {
  fn from(c: &CartridgeSaveState) -> Self {
    match (&c.mbc1, &c.mbc3, &c.mbc5) {
      (Some(s), None, None) => MapperSaveState::Mbc1(s.clone()),
      (None, Some(s), None) => MapperSaveState::Mbc3(s.clone()),
      (None, None, Some(s)) => MapperSaveState::Mbc5(s.clone()),
      _ => MapperSaveState::None,
    }
  }
}
