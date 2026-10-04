use arbitrary_int::{prelude::Integer, u13, u15};

use super::Mapper;

pub struct NoneMapper;

impl Mapper for NoneMapper {
  fn read_rom(&self, rom: &[u8], offset: u15) -> u8 {
    rom[offset.as_usize()]
  }

  fn read_ram(&self, ram: &[u8], offset: u13) -> u8 {
    ram[offset.as_usize()]
  }

  fn write_rom(&mut self, _offset: u15, _value: u8) {
    // No bank switching for MapperNone - ROM writes ignored
  }

  fn write_ram(&mut self, ram: &mut [u8], offset: u13, value: u8) {
    ram[offset.as_usize()] = value;
  }
}
