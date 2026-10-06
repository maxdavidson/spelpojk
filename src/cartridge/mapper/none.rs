use super::Mapper;

pub struct NoneMapper;

impl Mapper for NoneMapper {
  fn read_rom(&self, rom: &[u8], offset: u16) -> u8 {
    rom[offset as usize]
  }

  fn read_ram(&self, ram: &[u8], offset: u16) -> u8 {
    ram[offset as usize]
  }

  fn write_rom(&mut self, _offset: u16, _value: u8) {
    // No bank switching for MapperNone - ROM writes ignored
  }

  fn write_ram(&mut self, ram: &mut [u8], offset: u16, value: u8) {
    ram[offset as usize] = value;
  }
}
