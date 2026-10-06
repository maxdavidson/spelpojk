use super::Mapper;

#[derive(Default)]
pub struct Mbc1 {
  low_bank: u8,
  high_bank: u8,
  eight_bit_mode: bool,
}

impl Mbc1 {
  fn rom_bank(&self) -> u32 {
    let bank = if self.eight_bit_mode {
      u32::from(self.high_bank) << 5 | u32::from(self.low_bank)
    } else {
      u32::from(self.low_bank)
    };
    // MBC1 quirk: bank 0 is unreachable in the switchable window. The
    // power-on state (bank register = 0) shows bank 1 at 0x4000-0x7FFF.
    if bank == 0 {
      1
    } else {
      bank
    }
  }
}


impl Mapper for Mbc1 {
  fn read_rom(&self, rom: &[u8], offset: u16) -> u8 {
    let addr = offset as usize as u32;
    // MBC1 memory map (16 KiB banks):
    //   0x0000-0x3FFF -> ROM bank 0, fixed
    //   0x4000-0x7FFF -> ROM bank N (switchable)
    let index = if addr < 0x4000 {
      addr as usize
    } else {
      ((self.rom_bank() << 14) + (addr - 0x4000)) as usize
    };
    // Out-of-range bank: real hardware returns 0xFF.
    rom.get(index).copied().unwrap_or(0xFF)
  }

  fn read_ram(&self, ram: &[u8], offset: u16) -> u8 {
    ram.get(offset as usize).copied().unwrap_or(0xFF)
  }

  fn write_rom(&mut self, offset: u16, value: u8) {
    let off = offset as usize;
    match off {
      // Low 5 bits of the ROM bank number. (Writing 0 selects bank 1;
      // handled by the clamp in `rom_bank`.)
      0x2000..=0x3FFF => {
        self.low_bank = value & 0x1F;
      }
      // In 8-bit mode: high 3 bits of the ROM bank number.
      // In 5-bit mode (default): bit 0 selects the mode; the remaining
      // bits select the RAM bank and are not used for ROM banking here.
      0x4000..=0x7FFF => {
        if self.eight_bit_mode {
          self.high_bank = value & 0x7;
        } else {
          self.eight_bit_mode = value & 1 != 0;
        }
      }
      // 0x0000-0x1FFF is the ROM header; writes are ignored.
      _ => {}
    }
  }

  fn write_ram(&mut self, ram: &mut [u8], offset: u16, value: u8) {
    ram[offset as usize] = value;
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  /// 64 KiB (4 x 16 KiB banks) ROM with a position-dependent pattern,
  /// so any mapping error surfaces as a wrong byte.
  fn test_rom() -> Vec<u8> {
    (0..0x10000u32).map(|i| (i.wrapping_mul(7) >> 3) as u8).collect()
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
  fn out_of_range_bank_returns_ff() {
    let rom = test_rom();
    let mut m = Mbc1::default();
    m.write_rom(0x2000, 0x04); // bank 4: beyond 64 KiB
    assert_eq!(m.read_rom(&rom, 0x4000), 0xFF);
  }
}
