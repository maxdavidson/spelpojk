use super::Mapper;
use crate::engine::SaveStateError;

/// One external RAM bank: 8 KiB.
const RAM_BANK_LEN: usize = 0x2000;

pub struct Mbc5 {
  rom_low: u8,
  rom_high: bool,
  ram_bank: u8,
  ram_enabled: bool,
}

/// Power-on state: ROM bank 1 is selected (Pan Docs "MBC5": ROMB0's initial
/// value is 1), so the switchable area starts past the fixed bank.
impl Default for Mbc5 {
  fn default() -> Self {
    Self {
      rom_low: 1,
      rom_high: false,
      ram_bank: 0,
      ram_enabled: false,
    }
  }
}

impl Mbc5 {
  /// 9-bit ROM bank number. Unlike MBC1, bank 0 is reachable here.
  fn rom_bank(&self) -> u32 {
    (u32::from(self.rom_high) << 8) | u32::from(self.rom_low)
  }

  /// RAM byte index, or `None` when the RAM is disabled. The bank select
  /// is masked to the banks this cartridge's RAM has, so a 128 KiB cart
  /// reaches all 16 banks. Bit 3 is the rumble motor on rumble carts (Pan
  /// Docs MBC5 "Rumble": "bit 3 of the RAM Bank register is connected to
  /// the Rumble circuitry instead of the RAM chip"). Those carts never
  /// have more than 32 KiB of RAM, so the mask keeps bit 3 out of the
  /// index and a pulse leaves the selected bank alone.
  fn ram_index(&self, offset: u16, ram_len: usize) -> Option<usize> {
    if !self.ram_enabled {
      return None;
    }
    let banks = (ram_len / RAM_BANK_LEN).max(1);
    let bank = usize::from(self.ram_bank) & (banks - 1);
    Some(bank * RAM_BANK_LEN + usize::from(offset & 0x1FFF))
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
    // The ROM address lines past the image are not connected, so a bank
    // past the end mirrors onto the image (Pan Docs "MBC5").
    match rom.len() {
      0 => 0xFF,
      // A power-of-two image: the modulo is a mask.
      len if len.is_power_of_two() => rom[index as usize & (len - 1)],
      len => rom[index as usize % len],
    }
  }

  fn read_ram(&self, ram: &[u8], offset: u16) -> u8 {
    match self.ram_index(offset, ram.len()) {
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
    if let Some(i) = self.ram_index(offset, ram.len())
      && let Some(slot) = ram.get_mut(i)
    {
      *slot = value;
    }
  }

  fn debug_state(&self, _rom: &[u8]) -> super::MapperState {
    super::MapperState {
      rom_bank: self.rom_bank(),
      // Raw RAM-bank register. The effective bank depends on the cart's RAM
      // size, which this readout does not know; bit 3 is the motor on rumble
      // carts.
      ram_bank: Some(self.ram_bank),
      ram_enabled: self.ram_enabled,
    }
  }

  fn rumble(&self) -> bool {
    self.rumble_bit()
  }

  fn save_state(&self) -> super::MapperSaveState {
    super::MapperSaveState::Mbc5(super::Mbc5SaveState {
      rom_low: self.rom_low,
      rom_high: self.rom_high,
      ram_bank: self.ram_bank,
      ram_enabled: self.ram_enabled,
    })
  }

  fn check_state(
    &self,
    state: &super::MapperSaveState,
  ) -> Result<(), SaveStateError> {
    if let super::MapperSaveState::Mbc5(s) = state
      && s.ram_bank > 0x0F
    {
      return Err(SaveStateError::Invalid {
        field: "mbc5.ram_bank",
      });
    }
    Ok(())
  }

  fn load_state(&mut self, state: &super::MapperSaveState) {
    if let super::MapperSaveState::Mbc5(s) = state {
      self.rom_low = s.rom_low;
      self.rom_high = s.rom_high;
      self.ram_bank = s.ram_bank;
      self.ram_enabled = s.ram_enabled;
    }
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
    m.write_rom(0x3000, 0x01); // high bit: bank 0x103, past a 4-bank image
    assert_eq!(m.read_rom(&rom, 0x4000), rom[0xC000], "wraps onto bank 3");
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
  fn ram_bank_fifteen_is_reachable_on_128_kib() {
    // Banks 8-15 used to alias onto 0-7: the mask was 0x07 on every cart.
    let mut ram = vec![0u8; 16 * RAM_BANK_LEN];
    let mut m = Mbc5::default();
    m.write_rom(0x0000, 0x0A); // enable RAM
    m.write_rom(0x4000, 0x0F); // RAM bank 15
    m.write_ram(&mut ram, 0x0001, 0x42);
    assert_eq!(ram[15 * RAM_BANK_LEN + 1], 0x42);
    assert_eq!(ram[1], 0, "bank 15 must not alias bank 0");
    assert_eq!(m.read_ram(&ram, 0x0001), 0x42);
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

  #[test]
  fn rumble_bit_does_not_relocate_ram() {
    // Bit 3 drives the motor, not the RAM chip (Pan Docs MBC5
    // "Rumble"): a pulse must leave the selected RAM bank alone, or a
    // game rumbling mid-save loses its data to bank 8 ($FF reads,
    // dropped writes).
    let mut ram = vec![0u8; 0x8000];
    let mut m = Mbc5::default();
    m.write_rom(0x0000, 0x0A); // enable RAM
    m.write_ram(&mut ram, 0x0000, 0x42);
    assert_eq!(m.read_ram(&ram, 0x0000), 0x42);
    m.write_rom(0x4000, 0x08); // rumble on, still RAM bank 0
    assert!(m.rumble());
    assert_eq!(
      m.read_ram(&ram, 0x0000),
      0x42,
      "rumble pulse must not move RAM bank 0"
    );
    m.write_ram(&mut ram, 0x0000, 0x11);
    assert_eq!(ram[0], 0x11, "writes must still land in bank 0");
  }

  #[test]
  fn check_state_rejects_a_ram_bank_past_fifteen() {
    let mut state = Mbc5::default().save_state();
    if let super::super::MapperSaveState::Mbc5(s) = &mut state {
      s.ram_bank = 0x10;
    }
    assert!(matches!(
      Mbc5::default().check_state(&state),
      Err(SaveStateError::Invalid {
        field: "mbc5.ram_bank"
      })
    ));
  }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Mbc5SaveState {
  rom_low: u8,
  rom_high: bool,
  ram_bank: u8,
  ram_enabled: bool,
}
