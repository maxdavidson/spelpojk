use super::Mapper;
use crate::engine::SaveStateError;

/// The MBC2 keeps 512 four-bit RAM cells on the controller itself, so the
/// header's RAM size code is 0 for these carts. See `Cartridge::try_new`.
pub const RAM_LEN: usize = 0x200;

/// MBC2: up to 16 ROM banks of 16 KiB, and the built-in RAM above. Both
/// registers sit in the ROM window, and address bit 8 picks which one a
/// write reaches (Pan Docs "MBC2").
#[derive(Default)]
pub struct Mbc2 {
  rom_bank: u8,
  ram_enabled: bool,
}

impl Mbc2 {
  /// Switchable-window bank, 4 bits with the bank-0 quirk (0 behaves as 1).
  fn bank(&self) -> u32 {
    let bank = u32::from(self.rom_bank);
    if bank == 0 { 1 } else { bank }
  }
}

impl Mapper for Mbc2 {
  fn read_rom(&self, rom: &[u8], offset: u16) -> u8 {
    let addr = u32::from(offset);
    let index = if addr < 0x4000 {
      addr
    } else {
      (self.bank() << 14) + (addr - 0x4000)
    };
    // Unconnected ROM address lines mirror a bank past the end of the image.
    match rom.len() {
      0 => 0xFF,
      len => rom[index as usize % len],
    }
  }

  fn read_ram(&self, ram: &[u8], offset: u16) -> u8 {
    if !self.ram_enabled {
      return 0xFF;
    }
    // Only the low nibble of each cell exists; the high nibble reads as 1s.
    ram
      .get(usize::from(offset & 0x1FF))
      .map_or(0xFF, |cell| cell | 0xF0)
  }

  fn write_rom(&mut self, offset: u16, value: u8) {
    if offset >= 0x4000 {
      return;
    }
    // Address bit 8 clear: RAM enable (low nibble $A enables). Set: ROM bank.
    if offset & 0x0100 == 0 {
      self.ram_enabled = value & 0x0F == 0x0A;
    } else {
      self.rom_bank = value & 0x0F;
    }
  }

  fn write_ram(&mut self, ram: &mut [u8], offset: u16, value: u8) {
    if !self.ram_enabled {
      return;
    }
    if let Some(cell) = ram.get_mut(usize::from(offset & 0x1FF)) {
      *cell = value & 0x0F;
    }
  }

  fn debug_state(&self, _rom: &[u8]) -> super::MapperState {
    super::MapperState {
      rom_bank: self.bank(),
      // No RAM banking: the one 512-cell RAM is always selected.
      ram_bank: None,
      ram_enabled: self.ram_enabled,
    }
  }

  fn save_state(&self) -> super::MapperSaveState {
    super::MapperSaveState::Mbc2(Mbc2SaveState {
      rom_bank: self.rom_bank,
      ram_enabled: self.ram_enabled,
    })
  }

  fn check_state(
    &self,
    state: &super::MapperSaveState,
  ) -> Result<(), SaveStateError> {
    if let super::MapperSaveState::Mbc2(s) = state
      && s.rom_bank > 0x0F
    {
      return Err(SaveStateError::Invalid {
        field: "mbc2.rom_bank",
      });
    }
    Ok(())
  }

  fn load_state(&mut self, state: &super::MapperSaveState) {
    if let super::MapperSaveState::Mbc2(s) = state {
      self.rom_bank = s.rom_bank;
      self.ram_enabled = s.ram_enabled;
    }
  }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Mbc2SaveState {
  rom_bank: u8,
  ram_enabled: bool,
}

#[cfg(test)]
mod tests {
  use super::*;

  /// 64 KiB (4 x 16 KiB banks) ROM with a position-dependent pattern.
  // Deliberately wraps: position-dependent test pattern.
  #[allow(clippy::cast_possible_truncation)]
  fn test_rom() -> Vec<u8> {
    (0..0x10000u32)
      .map(|i| (i.wrapping_mul(7) >> 3) as u8)
      .collect()
  }

  #[test]
  fn bank_zero_selects_bank_one() {
    let rom = test_rom();
    let mut m = Mbc2::default();
    m.write_rom(0x0100, 0x00);
    assert_eq!(m.read_rom(&rom, 0x4000), rom[0x4000]);
  }

  #[test]
  fn address_bit_8_picks_the_register() {
    let rom = test_rom();
    let mut m = Mbc2::default();
    // Bit 8 clear: RAM enable, not a bank select.
    m.write_rom(0x0000, 0x03);
    assert_eq!(m.read_rom(&rom, 0x4000), rom[0x4000]);
    // Bit 8 set: bank select, with the upper nibble ignored.
    m.write_rom(0x2100, 0xF2);
    assert_eq!(m.read_rom(&rom, 0x4000), rom[2 * 0x4000]);
  }

  #[test]
  fn writes_to_the_switchable_window_are_ignored() {
    let rom = test_rom();
    let mut m = Mbc2::default();
    m.write_rom(0x4000, 0x02);
    m.write_rom(0x6000, 0x02);
    assert_eq!(m.read_rom(&rom, 0x4000), rom[0x4000]);
  }

  #[test]
  fn ram_is_four_bits_and_mirrors_every_512_bytes() {
    let mut ram = vec![0u8; RAM_LEN];
    let mut m = Mbc2::default();
    m.write_rom(0x0000, 0x0A);
    m.write_ram(&mut ram, 0x0005, 0xB7);
    assert_eq!(ram[5], 0x07);
    assert_eq!(m.read_ram(&ram, 0x0005), 0xF7);
    assert_eq!(m.read_ram(&ram, 0x0205), 0xF7, "A200 mirrors A000");
  }

  #[test]
  fn ram_is_gated_by_the_enable_register() {
    let mut ram = vec![0u8; RAM_LEN];
    let mut m = Mbc2::default();
    m.write_ram(&mut ram, 0x0000, 0x05);
    assert_eq!(ram[0], 0, "writes are dropped while disabled");
    assert_eq!(m.read_ram(&ram, 0x0000), 0xFF);
    m.write_rom(0x0000, 0x0A);
    m.write_ram(&mut ram, 0x0000, 0x05);
    assert_eq!(m.read_ram(&ram, 0x0000), 0xF5);
    m.write_rom(0x0000, 0x00);
    assert_eq!(m.read_ram(&ram, 0x0000), 0xFF);
  }

  #[test]
  fn check_state_rejects_a_bank_past_fifteen() {
    let mut state = Mbc2::default().save_state();
    if let super::super::MapperSaveState::Mbc2(s) = &mut state {
      s.rom_bank = 0x10;
    }
    assert!(matches!(
      Mbc2::default().check_state(&state),
      Err(SaveStateError::Invalid {
        field: "mbc2.rom_bank"
      })
    ));
  }
}
