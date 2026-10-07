/// Plain memory: VRAM, WRAM, OAM, HRAM, miscellaneous I/O, and the
/// interrupt registers.
///
/// Address ranges owned by devices (cartridge, APU, timer, serial) are
/// routed by the bus and never reach here.
use crate::SystemMode;

pub(crate) struct Memory {
  /// Video RAM bank 0 (8 KiB).
  pub(crate) vram: [u8; 0x2000],

  /// Video RAM bank 1 (8 KiB, CGB only, selected by VBK).
  /// The PPU keeps reading bank 0 until the phase-2 render path
  /// learns the tile bank bit.
  pub(crate) vram1: [u8; 0x2000],

  /// Work RAM Bank 0 (4 KiB) - always accessible
  pub(crate) wram_bank_0: [u8; 0x1000],

  /// Work RAM bank 1 (4 KiB): the fixed $D000 bank on DMG, and the
  /// SVBK default (banks 0 and 1 both select it) on CGB.
  pub(crate) wram_bank_1: [u8; 0x1000],

  /// Work RAM banks 2-7 (4 KiB each, CGB only, SVBK-selected).
  pub(crate) wram_high: [[u8; 0x1000]; 6],

  /// Stored VBK bit 0 / SVBK bits 0-2 (writes are masked; CGB only).
  pub(crate) vbk: u8,
  pub(crate) svbk: u8,

  /// Hardware mode: DMG ignores the banking registers (pure DMG
  /// behavior: single VRAM bank, fixed WRAM bank 1).
  pub(crate) mode: SystemMode,

  /// Object Attribute Memory (160 bytes for 40 sprites)
  pub(crate) oam: [u8; 0xA0],

  /// Miscellaneous I/O registers ($FF00-$FF7F except device ranges).
  pub(crate) io: [u8; 0x80],

  /// High RAM (127 bytes, fast internal RAM)
  pub(crate) hram: [u8; 0x7F],

  /// Interrupt Enable register (0xFFFF)
  pub(crate) ie: u8,
}

impl Memory {
  /// DMG memory. Test shorthand (all unit tests use DMG memory);
  /// production builds through [`Memory::new_in_mode`].
  #[allow(dead_code)]
  pub fn new() -> Self {
    Self::new_in_mode(SystemMode::Dmg)
  }

  pub fn new_in_mode(mode: SystemMode) -> Self {
    Self {
      vram: [0u8; 0x2000],
      vram1: [0u8; 0x2000],
      wram_bank_0: [0u8; 0x1000],
      wram_bank_1: [0u8; 0x1000],
      wram_high: std::array::from_fn(|_| [0u8; 0x1000]),
      vbk: 0,
      svbk: 0,
      oam: [0u8; 0xA0],
      io: [0u8; 0x80],
      hram: [0u8; 0x7F],
      ie: 0,
      mode,
    }
  }

  /// Currently selected VRAM bank (VBK bit 0; bank 0 unless CGB mode
  /// with bank 1 selected).
  fn vram_bank(&self) -> &[u8; 0x2000] {
    if self.mode == SystemMode::Cgb && self.vbk & 0x01 != 0 {
      &self.vram1
    } else {
      &self.vram
    }
  }

  fn vram_bank_mut(&mut self) -> &mut [u8; 0x2000] {
    if self.mode == SystemMode::Cgb && self.vbk & 0x01 != 0 {
      &mut self.vram1
    } else {
      &mut self.vram
    }
  }

  /// Currently selected $D000-bank (SVBK; 0 selects 1, like the MBC
  /// bank-0 quirk; fixed bank 1 outside CGB mode).
  fn wram_bank(&self) -> &[u8; 0x1000] {
    if self.mode == SystemMode::Cgb {
      match self.svbk {
        0 | 1 => &self.wram_bank_1,
        n => &self.wram_high[usize::from(n - 2)],
      }
    } else {
      &self.wram_bank_1
    }
  }

  fn wram_bank_mut(&mut self) -> &mut [u8; 0x1000] {
    if self.mode == SystemMode::Cgb {
      match self.svbk {
        0 | 1 => &mut self.wram_bank_1,
        n => &mut self.wram_high[usize::from(n - 2)],
      }
    } else {
      &mut self.wram_bank_1
    }
  }

  pub fn read(&self, address: u16) -> u8 {
    match address {
      // VRAM (selected bank)
      0x8000..=0x9FFF => self.vram_bank()[(address & 0x1FFF) as usize],

      // WRAM Bank 0
      0xC000..=0xCFFF => self.wram_bank_0[(address & 0x0FFF) as usize],

      // WRAM selected bank (fixed bank 1 on DMG)
      0xD000..=0xDFFF => self.wram_bank()[(address & 0x0FFF) as usize],

      // Echo RAM (mirror of 0xC000-0xDDFF)
      0xE000..=0xFDFF => self.read(address - 0x2000),

      // OAM (Object Attribute Memory)
      0xFE00..=0xFE9F => self.oam[(address & 0xFF) as usize],

      // CGB banking registers: unread high bits read 1; unmapped
      // ($FF) on DMG hardware.
      0xFF4F => {
        if self.mode == SystemMode::Cgb {
          0xFE | self.vbk
        } else {
          0xFF
        }
      }
      0xFF70 => {
        if self.mode == SystemMode::Cgb {
          0xF8 | self.svbk
        } else {
          0xFF
        }
      }

      // Miscellaneous I/O registers
      0xFF00..=0xFF7F => self.io[(address & 0x7F) as usize],

      // HRAM
      0xFF80..=0xFFFE => self.hram[(address & 0x7F) as usize],

      // Interrupt Enable register
      0xFFFF => self.ie,

      // Not usable; unmapped cartridge/device ranges never reach
      // here. Reads return $FF.
      _ => 0xFF,
    }
  }

  pub fn write(&mut self, address: u16, value: u8) {
    match address {
      // VRAM (selected bank)
      0x8000..=0x9FFF => {
        self.vram_bank_mut()[(address & 0x1FFF) as usize] = value;
      }

      // WRAM Bank 0
      0xC000..=0xCFFF => {
        self.wram_bank_0[(address & 0x0FFF) as usize] = value;
      }

      // WRAM selected bank (fixed bank 1 on DMG)
      0xD000..=0xDFFF => {
        self.wram_bank_mut()[(address & 0x0FFF) as usize] = value;
      }

      // Echo RAM (mirror of 0xC000-0xDDFF)
      0xE000..=0xFDFF => {
        self.write(address - 0x2000, value);
      }

      // OAM (Object Attribute Memory)
      0xFE00..=0xFE9F => {
        self.oam[(address & 0xFF) as usize] = value;
      }

      // CGB banking registers (masked; ignored outside CGB mode).
      0xFF4F => {
        if self.mode == SystemMode::Cgb {
          self.vbk = value & 0x01;
        }
      }
      0xFF70 => {
        if self.mode == SystemMode::Cgb {
          self.svbk = value & 0x07;
        }
      }


      // Miscellaneous I/O registers
      0xFF00..=0xFF7F => {
        if address == 0xFF50 {
          // Boot ROM disable (no boot ROM implemented; ignore).
        } else {
          self.io[(address & 0x7F) as usize] = value;
        }
      }

      // HRAM
      0xFF80..=0xFFFE => {
        self.hram[(address & 0x7F) as usize] = value;
      }

      // Interrupt Enable register
      0xFFFF => {
        self.ie = value;
      }

      // Not usable (writes ignored); unmapped cartridge/device
      // ranges never reach here.
      _ => {}
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn cgb() -> Memory {
    Memory::new_in_mode(SystemMode::Cgb)
  }

  #[test]
  fn dmg_ignores_banking_registers() {
    let mut mem = Memory::new();
    mem.write(0xFF4F, 0x01);
    mem.write(0xFF70, 0x07);
    // Unmapped on DMG hardware: reads $FF, banking unaffected.
    assert_eq!(mem.read(0xFF4F), 0xFF);
    assert_eq!(mem.read(0xFF70), 0xFF);
    mem.write(0x8000, 0x42);
    mem.write(0xD000, 0x24);
    assert_eq!(mem.read(0x8000), 0x42);
    assert_eq!(mem.read(0xD000), 0x24);
  }

  #[test]
  fn vram_banks_are_isolated() {
    let mut mem = cgb();
    mem.write(0x8000, 0xAA); // bank 0
    mem.write(0xFF4F, 0x01);
    assert_eq!(mem.read(0x8000), 0x00); // bank 1 starts zeroed
    mem.write(0x8000, 0x55);
    mem.write(0xFF4F, 0x00);
    assert_eq!(mem.read(0x8000), 0xAA);
    mem.write(0xFF4F, 0x01);
    assert_eq!(mem.read(0x8000), 0x55);
  }

  #[test]
  fn vbk_masks_and_reads_back() {
    let mut mem = cgb();
    mem.write(0xFF4F, 0xFF);
    assert_eq!(mem.read(0xFF4F), 0xFF); // 0xFE | 1
    mem.write(0xFF4F, 0x00);
    assert_eq!(mem.read(0xFF4F), 0xFE);
  }

  #[test]
  fn svbk_selects_banks_1_to_7() {
    let mut mem = cgb();
    for bank in 1..=7u8 {
      mem.write(0xFF70, bank);
      mem.write(0xD000, 0x10 + bank);
    }
    for bank in 1..=7u8 {
      mem.write(0xFF70, bank);
      assert_eq!(mem.read(0xD000), 0x10 + bank, "bank {bank}");
    }
    // Bank 0 is fixed regardless of SVBK.
    mem.write(0xFF70, 0x05);
    mem.write(0xC000, 0x77);
    mem.write(0xFF70, 0x02);
    assert_eq!(mem.read(0xC000), 0x77);
  }

  #[test]
  fn svbk_zero_selects_bank_1() {
    let mut mem = cgb();
    mem.write(0xFF70, 0x00);
    mem.write(0xD000, 0x42);
    mem.write(0xFF70, 0x01);
    assert_eq!(mem.read(0xD000), 0x42);
  }

  #[test]
  fn svbk_read_mask() {
    let mut mem = cgb();
    mem.write(0xFF70, 0xFF);
    assert_eq!(mem.read(0xFF70), 0xFF); // 0xF8 | 7
    mem.write(0xFF70, 0x02);
    assert_eq!(mem.read(0xFF70), 0xFA);
  }

  #[test]
  fn echo_mirrors_banked_wram() {
    let mut mem = cgb();
    mem.write(0xFF70, 0x03);
    mem.write(0xD010, 0x5A);
    assert_eq!(mem.read(0xF010), 0x5A); // echo of bank 3
    mem.write(0xFF70, 0x04);
    assert_eq!(mem.read(0xF010), 0x00); // bank 4 is separate
  }
}
