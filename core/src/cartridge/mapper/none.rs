use super::Mapper;

pub struct NoneMapper;

impl Mapper for NoneMapper {
  fn read_rom(&self, rom: &[u8], offset: u16) -> u8 {
    rom[offset as usize]
  }

  fn read_ram(&self, ram: &[u8], offset: u16) -> u8 {
    // No MBC: RAM (if any) is directly mapped. Missing RAM reads $FF.
    ram.get(offset as usize).copied().unwrap_or(0xFF)
  }

  fn write_rom(&mut self, _offset: u16, _value: u8) {
    // No bank switching for MapperNone - ROM writes ignored
  }

  fn write_ram(&mut self, ram: &mut [u8], offset: u16, value: u8) {
    if let Some(slot) = ram.get_mut(offset as usize) {
      *slot = value;
    }
  }

  fn debug_state(&self, _rom: &[u8]) -> super::MapperState {
    super::MapperState {
      rom_bank: 1,
      ram_bank: None,
      ram_enabled: false,
    }
  }

  fn save_state(&self) -> super::MapperSaveState {
    super::MapperSaveState::None
  }

  fn load_state(&mut self, _state: &super::MapperSaveState) {}
}
