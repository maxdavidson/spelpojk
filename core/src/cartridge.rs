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
  pub fn new(
    rom: impl Into<Cow<'static, [u8]>>,
  ) -> Result<Self, CartridgeError> {
    let rom = rom.into();
    let header = CartridgeHeader::new(&rom)?;
    let mapper_type = header.mapper_type()?;
    // MBC2 has its RAM on the chip, so its header declares none.
    let ram_len = match mapper_type {
      MapperType::MBC2 => MBC2_RAM_LEN,
      _ => RAM_BANK_SIZE * header.ram_banks()?,
    };
    let ram = vec![0u8; ram_len].into_boxed_slice();
    let mapper = AnyMapper::new(mapper_type, &rom)?;

    Ok(Self {
      rom,
      ram,
      mapper,
      battery_writes: 0,
    })
  }
}

impl Cartridge {
  /// The Nintendo logo in the header ($0104-$0133).
  pub(crate) fn logo(&self) -> &[u8] {
    self.rom.get(0x104..0x134).unwrap_or(&[])
  }

  /// The parsed header.
  ///
  /// Cannot fail for a cartridge built by [`Cartridge::new`]: the ROM is
  /// private and was validated at construction. The `Result` only keeps this
  /// accessor free of panics.
  ///
  /// # Errors
  ///
  /// Returns [`HeaderError`] when the header does not parse.
  pub fn header(&self) -> Result<CartridgeHeader<'_>, HeaderError> {
    CartridgeHeader::new(&self.rom)
  }

  /// The header's feature flags, if the header parses and has any.
  fn features(&self) -> Option<Features> {
    self.header().ok()?.features().ok()
  }

  /// Whether the header declares battery-backed RAM.
  pub fn has_battery(&self) -> bool {
    self
      .features()
      .is_some_and(|f| f.contains(Features::BATTERY))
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
      .features()
      .is_some_and(|f| f.contains(Features::RUMBLE))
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

  /// Snapshot of battery RAM and the mapper registers.
  pub(crate) fn snapshot(&self) -> CartridgeSaveState {
    CartridgeSaveState {
      ram: self.ram().into(),
      mapper: self.mapper.save_state(),
    }
  }

  /// Check a snapshot before any of it is applied. A snapshot from another
  /// mapper is refused, since its registers would be dropped silently. RAM
  /// is not checked: [`Cartridge::restore`] resizes it to this cartridge's
  /// size.
  pub(crate) fn check_snapshot(
    &self,
    state: &CartridgeSaveState,
  ) -> Result<(), SaveStateError> {
    if !self.mapper.accepts(&state.mapper) {
      return Err(SaveStateError::MapperMismatch);
    }
    self.mapper.check_state(&state.mapper)
  }

  /// Restore a snapshot taken by [`Cartridge::snapshot`].
  pub(crate) fn restore_snapshot(&mut self, state: &CartridgeSaveState) {
    self.restore(&state.ram, &state.mapper);
  }

  /// Identity of the ROM image: its global header checksum. A save state
  /// records it, so one is not loaded into a different game.
  pub(crate) fn rom_identity(&self) -> u16 {
    u16::from_be_bytes([self.rom[0x014E], self.rom[0x014F]])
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
  /// Tagged by the mapper the cartridge was using when the snapshot was taken.
  mapper: MapperSaveState,
}
