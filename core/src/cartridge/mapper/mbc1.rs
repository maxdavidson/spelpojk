use super::Mapper;
use crate::engine::SaveStateError;

/// One external RAM bank: 8 KiB.
const RAM_BANK_LEN: usize = 0x2000;

#[derive(Default)]
pub struct Mbc1 {
  low_bank: u8,
  /// The single secondary 2-bit register ($4000-$5FFF). One latch,
  /// reinterpreted by MODE at access time — not two latches chosen at
  /// write time. Pan Docs MBC1 "Banking Mode Select": the mode
  /// "control[s] the behaviour of the secondary 2-bit banking
  /// register", and "the program may freely switch between the two
  /// modes at any time" — which only works if the value survives the
  /// switch (a write-time split strands it in the inactive latch).
  bank2: u8,
  ram_mode: bool,
  ram_enabled: bool,
  /// An MBC1M multicart: BANK2 is wired one bit lower, and BANK1's bit 4
  /// is not connected, so each 256 KiB game sees banks $00-$0F.
  multicart: bool,
  /// `bank_mask` of the ROM this mapper was built from (see `new`).
  bank_mask: u32,
}

impl Mbc1 {
  /// The mapper for `rom`. A 1 MiB image with the Nintendo logo at the
  /// start of its second 256 KiB game is taken as an MBC1M multicart (the
  /// heuristic other emulators use; the header cannot tell).
  pub fn new(rom: &[u8]) -> Self {
    const LOGO: std::ops::Range<usize> = 0x104..0x134;
    let second = 0x10 * 0x4000;
    let multicart = rom.len() == 0x10_0000
      && rom.get(second + LOGO.start..second + LOGO.end) == rom.get(LOGO);
    Self {
      multicart,
      bank_mask: Self::bank_mask(rom),
      ..Self::default()
    }
  }

  /// Where BANK2 sits in the bank number: bit 5, or bit 4 on a multicart.
  fn bank2_shift(&self) -> u32 {
    if self.multicart { 4 } else { 5 }
  }

  /// Low 5 bits with the unreachable-bank-0 quirk (0 behaves as 1).
  fn low(&self) -> u32 {
    let low = u32::from(self.low_bank);
    if low == 0 { 1 } else { low }
  }

  /// Switchable-window bank. The secondary register feeds the high
  /// bits in BOTH modes (Pan Docs MBC1 4000–7FFF addressing diagram:
  /// "Mode 0 / Mode 1" share one row — "From 4000–5FFF bank register"
  /// plus "From 2000–3FFF bank register"). Do not "fix" RAM mode to
  /// `low()` alone: that drops the high bits and breaks 1 MiB+ carts.
  fn upper_bank(&self) -> u32 {
    let shift = self.bank2_shift();
    (u32::from(self.bank2) << shift) | (self.low() & ((1 << shift) - 1))
  }

  /// Fixed-window bank: bank 0 in ROM mode, `bank2 << 5` in RAM mode
  /// (matters for 1 MiB+ ROMs).
  fn lower_bank(&self) -> u32 {
    if self.ram_mode {
      u32::from(self.bank2) << self.bank2_shift()
    } else {
      0
    }
  }

  /// RAM byte index, or `None` when the RAM is disabled. In RAM mode
  /// the secondary register banks RAM; in ROM mode RAM is bank 0 (the
  /// AND-gate behaviour Pan Docs describes under "Banking Mode
  /// Select"). The bank is masked to the banks this cartridge has, so an
  /// 8 KiB cart answers every RAM bank from its one bank.
  fn ram_index(&self, offset: u16, ram_len: usize) -> Option<usize> {
    if !self.ram_enabled {
      return None;
    }
    let banks = u32::try_from((ram_len / RAM_BANK_LEN).max(1))
      .unwrap_or(1)
      .next_power_of_two();
    let bank = (if self.ram_mode {
      u32::from(self.bank2)
    } else {
      0
    }) & (banks - 1);
    Some(((bank << 13) | u32::from(offset & 0x1FFF)) as usize)
  }

  /// Bank-number mask for this ROM image. Pan Docs MBC1: "If the ROM
  /// Bank Number is set to a higher value than the number of banks in
  /// the cart, the bank number is masked to the required number of
  /// bits." Counts are powers of two (header $0148); a short test
  /// image rounds up, and any bank that still misses reads $FF below.
  /// Applied AFTER the 00→01 quirk, which compares the full 5-bit
  /// register (so bank 0 stays reachable on small ROMs by setting bit
  /// 4 with the low bits clear).
  fn bank_mask(rom: &[u8]) -> u32 {
    let banks = u32::try_from(rom.len() / 0x4000).unwrap_or(u32::MAX);
    banks.max(1).next_power_of_two().saturating_sub(1)
  }
}

impl Mapper for Mbc1 {
  fn read_rom(&self, rom: &[u8], offset: u16) -> u8 {
    let addr = u32::from(offset);
    // MBC1 memory map (16 KiB banks):
    //   0x0000-0x3FFF -> lower bank (fixed 0, or bank2 << 5 in RAM mode)
    //   0x4000-0x7FFF -> upper bank (switchable)
    let mask = self.bank_mask;
    let index = if addr < 0x4000 {
      ((self.lower_bank() & mask) << 14) + addr
    } else {
      ((self.upper_bank() & mask) << 14) + (addr - 0x4000)
    };
    // Past the image end (only reachable for odd-sized test images):
    // real hardware mirrors or floats the lines, neither of which a
    // ROM can depend on; $FF is the safe backstop.
    rom.get(index as usize).copied().unwrap_or(0xFF)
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
      // Low 5 bits of the ROM bank number.
      0x2000..=0x3FFF => {
        self.low_bank = value & 0x1F;
      }
      // Secondary 2-bit register: one latch, whatever the mode. MODE
      // decides at access time whether it feeds ROM high bits, the
      // fixed window, RAM, or several at once — never here.
      0x4000..=0x5FFF => {
        self.bank2 = value & 0x03;
      }
      // Banking mode select: 0 = ROM mode, 1 = RAM mode.
      0x6000..=0x7FFF => {
        self.ram_mode = value & 0x01 != 0;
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

  fn debug_state(&self, rom: &[u8]) -> super::MapperState {
    super::MapperState {
      rom_bank: self.upper_bank() & Self::bank_mask(rom),
      // Effective RAM bank (mode-gated), matching `ram_index`.
      ram_bank: Some(if self.ram_mode { self.bank2 } else { 0 }),
      ram_enabled: self.ram_enabled,
    }
  }

  fn save_state(&self) -> super::MapperSaveState {
    super::MapperSaveState::Mbc1(super::Mbc1SaveState {
      low_bank: self.low_bank,
      bank2: self.bank2,
      ram_mode: self.ram_mode,
      ram_enabled: self.ram_enabled,
    })
  }

  fn check_state(
    &self,
    state: &super::MapperSaveState,
  ) -> Result<(), SaveStateError> {
    if let super::MapperSaveState::Mbc1(s) = state {
      if s.low_bank > 0x1F {
        return Err(SaveStateError::Invalid {
          field: "mbc1.low_bank",
        });
      }
      if s.bank2 > 0x03 {
        return Err(SaveStateError::Invalid {
          field: "mbc1.bank2",
        });
      }
    }
    Ok(())
  }

  fn load_state(&mut self, state: &super::MapperSaveState) {
    if let super::MapperSaveState::Mbc1(s) = state {
      self.low_bank = s.low_bank;
      self.bank2 = s.bank2;
      self.ram_mode = s.ram_mode;
      self.ram_enabled = s.ram_enabled;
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
    let m = Mbc1::new(&rom);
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
    let mut m = Mbc1::new(&rom);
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
    let mut m = Mbc1::new(&rom);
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
    let mut m = Mbc1::new(&rom);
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
  fn debug_bank_matches_the_bank_reads_use() {
    // Bank 4 on a 64 KiB cart reads bank 0, so the readout must say 0 too.
    let rom = test_rom();
    let mut m = Mbc1::new(&rom);
    m.write_rom(0x2000, 0x04);
    assert_eq!(m.debug_state(&rom).rom_bank(), 0);
  }

  #[test]
  fn bank_number_masked_to_cart_size() {
    // Pan Docs MBC1: "If the ROM Bank Number is set to a higher value
    // than the number of banks in the cart, the bank number is masked
    // to the required number of bits." 64 KiB = 4 banks needs 2 bits,
    // so bank 4 selects bank 0 — not $FF. (The quirk compares the full
    // 5-bit register: 4 != 0, so no bump to 1 either.)
    let rom = test_rom();
    let mut m = Mbc1::new(&rom);
    m.write_rom(0x2000, 0x04); // bank 4: beyond 64 KiB
    assert_eq!(
      m.read_rom(&rom, 0x4000),
      rom[0x0000],
      "bank 4 on a 4-bank cart must wrap to bank 0"
    );
  }

  #[test]
  #[allow(clippy::cast_possible_truncation)]
  fn secondary_register_survives_mode_switch() {
    // Hardware has ONE secondary register reinterpreted by MODE at
    // access time (Pan Docs MBC1 "Banking Mode Select": the mode
    // "control[s] the behaviour of the secondary 2-bit banking
    // register"). A BANK2 write in one mode must take effect in the
    // other after a switch — a write-time split strands it.
    let rom: Vec<u8> = (0..0x88000u32)
      .map(|i| (i.wrapping_mul(7) >> 3) as u8)
      .collect();
    let mut ram = vec![0u8; 0x8000];
    let mut m = Mbc1::new(&rom);
    m.write_rom(0x2000, 0x01); // low = 1
    m.write_rom(0x4000, 0x01); // bank2 = 1, written in ROM mode
    // ROM mode: the switchable window sees the high bits.
    assert_eq!(
      m.read_rom(&rom, 0x4000),
      rom[(0x21u32 << 14) as usize],
      "bank2 must feed the upper window in ROM mode"
    );
    // Switch to RAM mode: the SAME latch now banks RAM...
    m.write_rom(0x0000, 0x0A); // enable RAM
    m.write_rom(0x6000, 0x01); // RAM mode
    m.write_ram(&mut ram, 0x0000, 0x77);
    assert_eq!(ram[0x2000], 0x77, "bank2 must bank RAM in RAM mode");
    // ...and the fixed window (bank2 << 5), while the switchable
    // window keeps its high bits in both modes (Pan Docs 4000–7FFF
    // diagram: one shared "Mode 0 / Mode 1" row).
    assert_eq!(
      m.read_rom(&rom, 0x0000),
      rom[(0x20u32 << 14) as usize],
      "bank2 must feed the fixed window in RAM mode"
    );
    assert_eq!(
      m.read_rom(&rom, 0x4000),
      rom[(0x21u32 << 14) as usize],
      "bank2 must still feed the upper window in RAM mode"
    );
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

  /// An 8 KiB cart answers every RAM bank from its one bank.
  #[test]
  fn ram_banks_mirror_on_a_small_cart() {
    let mut ram = vec![0u8; 0x2000];
    let mut m = Mbc1::default();
    m.write_rom(0x0000, 0x0A);
    m.write_rom(0x6000, 0x01); // RAM mode
    m.write_rom(0x4000, 0x02); // RAM bank 2
    m.write_ram(&mut ram, 0x0000, 0x5A);
    assert_eq!(ram[0], 0x5A);
    assert_eq!(m.read_ram(&ram, 0x0000), 0x5A);
  }

  #[test]
  fn check_state_rejects_out_of_range_registers() {
    let mut state = Mbc1::default().save_state();
    if let super::super::MapperSaveState::Mbc1(s) = &mut state {
      s.low_bank = 0x20;
    }
    assert!(matches!(
      Mbc1::default().check_state(&state),
      Err(SaveStateError::Invalid {
        field: "mbc1.low_bank"
      })
    ));
  }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Mbc1SaveState {
  low_bank: u8,
  bank2: u8,
  ram_mode: bool,
  ram_enabled: bool,
}
