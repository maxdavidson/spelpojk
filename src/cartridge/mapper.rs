use arbitrary_int::{u13, u15};
use enum_dispatch::enum_dispatch;
use thiserror::Error;

mod none;

use none::*;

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

#[enum_dispatch(AnyMapper)]
pub trait Mapper {
  /// Read from ROM at the given offset
  fn read_rom(&self, rom: &[u8], offset: u15) -> u8;

  /// Read from RAM at the given offset
  fn read_ram(&self, ram: &[u8], offset: u13) -> u8;

  /// Write to ROM area - updates mapper registers
  fn write_rom(&mut self, offset: u15, value: u8);

  /// Write to RAM at the given offset
  fn write_ram(&mut self, ram: &mut [u8], offset: u13, value: u8);
}

#[enum_dispatch]
pub enum AnyMapper {
  NoneMapper,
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
      mapper => Err(MapperError::NotImplemented { mapper }),
    }
  }
}
