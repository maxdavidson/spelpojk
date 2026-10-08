use super::Mapper;

#[derive(Default)]
pub struct Mbc1 {
  low_bank: u8,
  high_bank: u8,
  ram_bank: u8,
  ram_mode: bool,
  ram_enabled: bool,
}

impl Mbc1 {
  /// Low 5 bits with the unreachable-bank-0 quirk (0 behaves as 1).
  fn low(&self) -> u32 {
    let low = u32::from(self.low_bank);
    if low == 0 { 1 } else { low }
  }

  /// Switchable-window bank: full bank number in ROM mode, low bits
  /// only in RAM mode.
  fn upper_bank(&self) -> u32 {
    if self.ram_mode {
      self.low()
    } else {
      (u32::from(self.high_bank) << 5) | self.low()
    }
  }

  /// Fixed-window bank: bank 0 in ROM mode, `high << 5` in RAM mode
  /// (matters for 1 MiB+ ROMs).
  fn lower_bank(&self) -> u32 {
    if self.ram_mode {
      u32::from(self.high_bank) << 5
    } else {
      0
    }
  }

  /// RAM byte index, or `None` when the RAM is disabled.
  fn ram_index(&self, offset: u16) -> Option<usize> {
    if !self.ram_enabled {
      return None;
    }
    let bank = if self.ram_mode {
      u32::from(self.ram_bank)
    } else {
      0
    };
    Some(((bank << 13) | u32::from(offset & 0x1FFF)) as usize)
  }
}

impl Mapper for Mbc1 {
  fn read_rom(&self, rom: &[u8], offset: u16) -> u8 {
    let addr = u32::from(offset);
    // MBC1 memory map (16 KiB banks):
    //   0x0000-0x3FFF -> lower bank (fixed 0, or high << 5 in RAM mode)
    //   0x4000-0x7FFF -> upper bank (switchable)
    let index = if addr < 0x4000 {
      (self.lower_bank() << 14) + addr
    } else {
      (self.upper_bank() << 14) + (addr - 0x4000)
    };
    // Out-of-range bank: real hardware returns 0xFF.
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
      // Low 5 bits of the ROM bank number.
      0x2000..=0x3FFF => {
        self.low_bank = value & 0x1F;
      }
      // RAM mode: RAM bank (2 bits). ROM mode: high 2 bits of ROM bank.
      // Interpreted under the mode latched at write time.
      0x4000..=0x5FFF => {
        if self.ram_mode {
          self.ram_bank = value & 0x03;
        } else {
          self.high_bank = value & 0x03;
        }
      }
      // Banking mode select: 0 = ROM mode, 1 = RAM mode.
      0x6000..=0x7FFF => {
        self.ram_mode = value & 0x01 != 0;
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
      rom_bank: self.upper_bank(),
      ram_bank: Some(self.ram_bank),
      ram_enabled: self.ram_enabled,
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  /// 64 KiB (4 x 16 KiB banks) ROM with a position-dependent pattern,
  /// so any mapping error surfaces as a wrong byte.
  // Deliberately wraps: position-dependent test pattern.
  #[allow(clippy::cast_possible_truncation)]
  fn test_rom() -> Vec<u8> {
    (0..0x10000u32)
      .map(|i| (i.wrapping_mul(7) >> 3) as u8)
      .collect()
  }

  #[test]
  fn lower_window_is_always_bank0() {
    let rom = test_rom();
    let m = Mbc1::default();
    for addr in [0x0000u16, 0x0100, 0x0430, 0x1234, 0x3FFF] {
      assert_eq!(
        m.read_rom(&rom, addr),
        rom[addr as usize],
        "cpu {addr:#06x} must map to file {addr:#06x} in bank 0"
      );
    }
  }

  #[test]
  fn upper_window_follows_selected_bank() {
    let rom = test_rom();
    let mut m = Mbc1::default();
    m.write_rom(0x2000, 0x01); // select bank 1
    for addr in [0x4000u16, 0x4220, 0x7FFE, 0x7FFF] {
      let file = (1u32 << 14) + u32::from(addr - 0x4000);
      assert_eq!(
        m.read_rom(&rom, addr),
        rom[file as usize],
        "cpu {addr:#06x} in bank 1 must map to file {file:#06x}"
      );
    }
  }

  #[test]
  fn writing_zero_selects_bank1() {
    // MBC1 quirk: bank 0 is unreachable via the low-bits register alone.
    let rom = test_rom();
    let mut m = Mbc1::default();
    m.write_rom(0x2000, 0x00);
    assert_eq!(
      m.read_rom(&rom, 0x4000),
      rom[0x4000],
      "writing 0 to the bank register must select bank 1"
    );
  }

  #[test]
  #[allow(clippy::cast_possible_truncation)]
  fn zero_low_bits_bump_high_bank() {
    // The quirk applies to the low 5 bits, not the whole number:
    // high=1, low=0 must read bank 0x21, not 0x20.
    // (The ROM pattern below deliberately wraps.)
    let rom: Vec<u8> = (0..0x88000u32)
      .map(|i| (i.wrapping_mul(7) >> 3) as u8)
      .collect();
    let mut m = Mbc1::default();
    m.write_rom(0x4000, 0x01); // high = 1 (ROM mode)
    m.write_rom(0x2000, 0x00); // low = 0 -> behaves as 1
    let file = (0x21u32 << 14) as usize;
    assert_eq!(
      m.read_rom(&rom, 0x4000),
      rom[file],
      "high=1 low=0 must map to bank 0x21"
    );
  }

  #[test]
  fn out_of_range_bank_returns_ff() {
    let rom = test_rom();
    let mut m = Mbc1::default();
    m.write_rom(0x2000, 0x04); // bank 4: beyond 64 KiB
    assert_eq!(m.read_rom(&rom, 0x4000), 0xFF);
  }

  #[test]
  fn ram_gated_by_enable() {
    let mut ram = vec![0u8; 0x2000];
    let mut m = Mbc1::default();
    // Disabled out of reset: reads $FF, writes ignored.
    assert_eq!(m.read_ram(&ram, 0x0000), 0xFF);
    m.write_ram(&mut ram, 0x0000, 0x42);
    assert_eq!(ram[0], 0);
    // 0x0A enables; any other low nibble disables.
    m.write_rom(0x0000, 0x0A);
    m.write_ram(&mut ram, 0x0000, 0x42);
    assert_eq!(m.read_ram(&ram, 0x0000), 0x42);
    m.write_rom(0x0000, 0x00);
    assert_eq!(m.read_ram(&ram, 0x0000), 0xFF);
  }

  #[test]
  fn ram_banking_mode_selects_banks() {
    let mut ram = vec![0u8; 0x8000];
    let mut m = Mbc1::default();
    m.write_rom(0x0000, 0x0A); // enable RAM
    m.write_rom(0x6000, 0x01); // RAM mode
    m.write_rom(0x4000, 0x02); // RAM bank 2
    m.write_ram(&mut ram, 0x0000, 0x77);
    assert_eq!(ram[0x4000], 0x77);
    assert_eq!(m.read_ram(&ram, 0x0000), 0x77);
    // ROM mode ignores the RAM bank register: bank 0.
    m.write_rom(0x6000, 0x00);
    m.write_ram(&mut ram, 0x0000, 0x11);
    assert_eq!(ram[0], 0x11);
  }
}
