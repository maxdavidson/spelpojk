use enum_dispatch::enum_dispatch;
use thiserror::Error;

mod mbc1;
mod none;

use mbc1::Mbc1;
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

#[enum_dispatch(AnyMapper)]
pub trait Mapper {
  /// Read from ROM at the given offset (15-bit, 32 KiB window)
  fn read_rom(&self, rom: &[u8], offset: u16) -> u8;

  /// Read from RAM at the given offset (13-bit, 8 KiB window)
  fn read_ram(&self, ram: &[u8], offset: u16) -> u8;

  /// Write to ROM area - updates mapper registers
  fn write_rom(&mut self, offset: u16, value: u8);

  /// Write to RAM at the given offset
  fn write_ram(&mut self, ram: &mut [u8], offset: u16, value: u8);
}

#[enum_dispatch]
pub enum AnyMapper {
  NoneMapper,
  Mbc1,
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
      mapper => Err(MapperError::NotImplemented { mapper }),
    }
  }
}
