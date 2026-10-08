use super::Mapper;

#[derive(Default)]
pub struct Mbc5 {
  rom_low: u8,
  rom_high: bool,
  ram_bank: u8,
  ram_enabled: bool,
}

impl Mbc5 {
  /// 9-bit ROM bank number. Unlike MBC1, bank 0 is reachable here.
  fn rom_bank(&self) -> u32 {
    (u32::from(self.rom_high) << 8) | u32::from(self.rom_low)
  }

  /// RAM byte index, or `None` when the RAM is disabled.
  fn ram_index(&self, offset: u16) -> Option<usize> {
    if !self.ram_enabled {
      return None;
    }
    Some(
      ((u32::from(self.ram_bank) << 13) | u32::from(offset & 0x1FFF)) as usize,
    )
  }

  /// Bit 3 of the RAM-bank register drives the rumble motor on
  /// rumble carts. Only meaningful when the header declares RUMBLE;
  /// see `Cartridge::rumble`.
  fn rumble_bit(&self) -> bool {
    self.ram_bank & 0x08 != 0
  }
}

impl Mapper for Mbc5 {
  fn read_rom(&self, rom: &[u8], offset: u16) -> u8 {
    let addr = u32::from(offset);
    let index = if addr < 0x4000 {
      addr
    } else {
      (self.rom_bank() << 14) + (addr - 0x4000)
    };
    rom.get(index as usize).copied().unwrap_or(0xFF)
  }

  fn read_ram(&self, ram: &[u8], offset: u16) -> u8 {
    match self.ram_index(offset) {
      Some(i) => ram.get(i).copied().unwrap_or(0xFF),
      None => 0xFF,
    }
  }

  fn write_rom(&mut self, offset: u16, value: u8) {
    let off = offset as usize;
    match off {
      // RAM enable: low nibble 0xA enables, anything else disables.
      0x0000..=0x1FFF => {
        self.ram_enabled = value & 0x0F == 0x0A;
      }
      // ROM bank low 8 bits.
      0x2000..=0x2FFF => {
        self.rom_low = value;
      }
      // ROM bank bit 8.
      0x3000..=0x3FFF => {
        self.rom_high = value & 0x01 != 0;
      }
      // RAM bank (low 4 bits; bit 3 is the rumble motor on rumble carts).
      0x4000..=0x5FFF => {
        self.ram_bank = value & 0x0F;
      }
      _ => {}
    }
  }

  fn write_ram(&mut self, ram: &mut [u8], offset: u16, value: u8) {
    if let Some(i) = self.ram_index(offset)
      && let Some(slot) = ram.get_mut(i)
    {
      *slot = value;
    }
  }

  fn debug_state(&self) -> super::MapperState {
    super::MapperState {
      rom_bank: self.rom_bank(),
      ram_bank: Some(self.ram_bank),
      ram_enabled: self.ram_enabled,
    }
  }

  fn rumble(&self) -> bool {
    self.rumble_bit()
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  // Deliberately wraps: position-dependent test pattern.
  #[allow(clippy::cast_possible_truncation)]
  fn test_rom() -> Vec<u8> {
    (0..0x10000u32)
      .map(|i| (i.wrapping_mul(7) >> 3) as u8)
      .collect()
  }

  #[test]
  fn bank0_reachable_no_quirk() {
    // Unlike MBC1, MBC5 maps bank 0 into the switchable window.
    let rom = test_rom();
    let m = Mbc5::default();
    assert_eq!(m.read_rom(&rom, 0x4000), rom[0x0000]);
  }

  #[test]
  fn nine_bit_banking() {
    let rom = test_rom();
    let mut m = Mbc5::default();
    m.write_rom(0x2000, 0x03); // low = 3
    assert_eq!(m.read_rom(&rom, 0x4000), rom[0xC000]);
    m.write_rom(0x3000, 0x01); // high bit: bank 0x103, out of range
    assert_eq!(m.read_rom(&rom, 0x4000), 0xFF);
    m.write_rom(0x3000, 0x00); // clear: back to bank 3
    assert_eq!(m.read_rom(&rom, 0x4000), rom[0xC000]);
  }

  #[test]
  fn ram_gated_and_banked() {
    let mut ram = vec![0u8; 0x8000];
    let mut m = Mbc5::default();
    assert_eq!(m.read_ram(&ram, 0x0000), 0xFF);
    m.write_ram(&mut ram, 0x0000, 0x42);
    assert_eq!(ram[0], 0);
    m.write_rom(0x0000, 0x0A);
    m.write_rom(0x4000, 0x01); // RAM bank 1
    m.write_ram(&mut ram, 0x0000, 0x42);
    assert_eq!(ram[0x2000], 0x42);
    assert_eq!(m.read_ram(&ram, 0x0000), 0x42);
    m.write_rom(0x0000, 0x00);
    assert_eq!(m.read_ram(&ram, 0x0000), 0xFF);
  }

  #[test]
  fn rumble_bit_tracks_register() {
    let m = Mbc5::default();
    assert!(!m.rumble());
    let mut m = Mbc5::default();
    m.write_rom(0x4000, 0x08);
    assert!(m.rumble());
    m.write_rom(0x4000, 0x00);
    assert!(!m.rumble());
  }
}
