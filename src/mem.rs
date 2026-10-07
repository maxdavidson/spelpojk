use crate::time::Speed;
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

  /// CGB background palette RAM: 8 palettes x 4 colors x 2 bytes
  /// (15-bit BGR, little-endian). Indexed by BCPS.
  pub(crate) pal_bg: [u8; 64],
  /// CGB object palette RAM, indexed by OCPS.
  pub(crate) pal_obj: [u8; 64],
  /// Stored palette-spec bytes (index bits 0-5 + auto-increment bit 7;
  /// bit 6 reads 0). CGB only.
  pub(crate) pal_bg_idx: u8,
  pub(crate) pal_obj_idx: u8,

  /// KEY1 ($FF4D) switch-armed bit, and the CPU clock speed it
  /// selects once STOP runs the handshake. CGB only; DMG reads $FF.
  pub(crate) key1_armed: bool,
  pub(crate) speed: Speed,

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
      pal_bg: [0u8; 64],
      pal_obj: [0u8; 64],
      pal_bg_idx: 0,
      pal_obj_idx: 0,
      key1_armed: false,
      speed: Speed::Normal,
      oam: [0u8; 0xA0],
      io: [0u8; 0x80],
      hram: [0u8; 0x7F],
      ie: 0,
      mode,
    }
  }

  /// One VRAM byte from an explicit bank (0 or 1), bypassing the
  /// selected bank. The PPU uses this for CGB tile-bank attributes;
  /// outside CGB mode every lookup collapses to bank 0.
  pub(crate) fn vram_at(&self, bank: u8, offset: usize) -> u8 {
    debug_assert!(offset < 0x2000);
    if self.mode == SystemMode::Cgb && bank & 0x01 != 0 {
      self.vram1[offset]
    } else {
      self.vram[offset]
    }
  }

  /// Run the KEY1/STOP speed-switch handshake: if the switch is armed,
  /// flip the CPU clock and disarm. Returns the resulting speed.
  pub(crate) fn perform_speed_switch(&mut self) -> Speed {
    if self.key1_armed {
      self.speed = match self.speed {
        Speed::Normal => Speed::Double,
        Speed::Double => Speed::Normal,
      };
      self.key1_armed = false;
    }
    self.speed
  }

  /// Current CPU clock speed. Normal speed on DMG hardware, where the
  /// banking registers that drive the switch don't exist.
  pub(crate) fn speed(&self) -> Speed {
    self.speed
  }

  /// One color from CGB palette RAM (BGR555) as `palette` selects and
  /// `id` (0-3) picks within it. Outside CGB mode there is no palette
  /// RAM, so callers must not reach here in DMG mode.
  pub(crate) fn cgb_palette_color(ram: &[u8; 64], palette: u8, id: u8) -> u16 {
    let base = (usize::from(palette & 0x07) * 8) + usize::from(id & 0x03) * 2;
    u16::from(ram[base]) | u16::from(ram[base + 1]) << 8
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

      // KEY1 ($FF4D): bit 7 is the read-only current speed, bit 0 the
      // read/write armed flag, bits 1-6 read 1. Unmapped ($FF) on DMG.
      0xFF4D => {
        if self.mode == SystemMode::Cgb {
          let speed = u8::from(self.speed == Speed::Double) << 7;
          0x7E | speed | u8::from(self.key1_armed)
        } else {
          0xFF
        }
      }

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
      // CGB palette specs: index + auto-increment flag; unmapped
      // ($FF) on DMG hardware.
      0xFF68 | 0xFF6A => {
        if self.mode == SystemMode::Cgb {
          if address == 0xFF68 {
            self.pal_bg_idx
          } else {
            self.pal_obj_idx
          }
        } else {
          0xFF
        }
      }
      0xFF69 | 0xFF6B => {
        if self.mode == SystemMode::Cgb {
          let (ram, idx) = if address == 0xFF69 {
            (&self.pal_bg, self.pal_bg_idx)
          } else {
            (&self.pal_obj, self.pal_obj_idx)
          };
          ram[usize::from(idx & 0x3F)]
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

      // KEY1: only bit 0 (arm) is writable; the speed bit is hardware-owned
      // and changes on the STOP handshake, not on a write.
      0xFF4D => {
        if self.mode == SystemMode::Cgb {
          self.key1_armed = value & 0x01 != 0;
        }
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
      // CGB palette specs (index bits 0-5 kept, auto-increment bit 7
      // kept, bit 6 reads 0) and data. The index auto-increments after
      // data *writes* only. Ignored outside CGB mode.
      0xFF68 | 0xFF6A => {
        if self.mode == SystemMode::Cgb {
          let slot = if address == 0xFF68 {
            &mut self.pal_bg_idx
          } else {
            &mut self.pal_obj_idx
          };
          *slot = value & 0xBF;
        }
      }
      0xFF69 | 0xFF6B => {
        if self.mode == SystemMode::Cgb {
          let (ram, idx) = if address == 0xFF69 {
            (&mut self.pal_bg, &mut self.pal_bg_idx)
          } else {
            (&mut self.pal_obj, &mut self.pal_obj_idx)
          };
          ram[usize::from(*idx & 0x3F)] = value;
          if *idx & 0x80 != 0 {
            *idx = (*idx & 0x80) | ((*idx + 1) & 0x3F);
          }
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

  #[test]
  fn palette_regs_ignored_in_dmg() {
    let mut mem = Memory::new();
    mem.write(0xFF68, 0x80);
    mem.write(0xFF69, 0x1F);
    assert_eq!(mem.read(0xFF68), 0xFF);
    assert_eq!(mem.read(0xFF69), 0xFF);
    assert_eq!(mem.read(0xFF6A), 0xFF);
    assert_eq!(mem.read(0xFF6B), 0xFF);
  }

  #[test]
  fn palette_spec_mask_and_data_round_trip() {
    let mut mem = cgb();
    mem.write(0xFF68, 0xFF); // index 0x3F, auto-inc on, bit 6 cleared
    assert_eq!(mem.read(0xFF68), 0xBF);
    mem.write(0xFF69, 0x1F);
    mem.write(0xFF69, 0x03);
    // Auto-incremented twice: index now 0x81.
    assert_eq!(mem.read(0xFF68), 0x81);
    // Disable auto-inc, rewind, read back the two bytes
    // (written at 0x3F then, after wrap, 0x00).
    mem.write(0xFF68, 0x3F);
    assert_eq!(mem.read(0xFF69), 0x1F);
    mem.write(0xFF68, 0x00);
    assert_eq!(mem.read(0xFF69), 0x03);
  }

  #[test]
  fn palette_reads_do_not_advance_index() {
    let mut mem = cgb();
    mem.write(0xFF68, 0x80); // auto-inc on, index 0
    mem.write(0xFF69, 0xAA);
    // Write advanced to 1; reads leave it there.
    assert_eq!(mem.read(0xFF68), 0x81);
    let _ = mem.read(0xFF69);
    let _ = mem.read(0xFF69);
    assert_eq!(mem.read(0xFF68), 0x81);
  }

  #[test]
  fn key1_unmapped_in_dmg() {
    let mut mem = Memory::new();
    mem.write(0xFF4D, 0x01);
    assert_eq!(mem.read(0xFF4D), 0xFF);
    // The handshake can never fire without an armed KEY1.
    assert_eq!(mem.perform_speed_switch(), Speed::Normal);
  }

  #[test]
  fn key1_arm_and_switch() {
    let mut mem = cgb();
    // Bits 1-6 read 1; speed bit 7 clear while normal; bit 0 = armed.
    assert_eq!(mem.read(0xFF4D), 0x7E);
    mem.write(0xFF4D, 0xFF); // only bit 0 is writable
    assert_eq!(mem.read(0xFF4D), 0x7F);
    // Handshake flips the clock and disarms automatically.
    assert_eq!(mem.perform_speed_switch(), Speed::Double);
    assert_eq!(mem.read(0xFF4D), 0xFE);
    // Disarmed now: another handshake is a no-op.
    assert_eq!(mem.perform_speed_switch(), Speed::Double);
  }

  #[test]
  fn key1_switches_back_to_normal() {
    let mut mem = cgb();
    mem.write(0xFF4D, 0x01);
    mem.perform_speed_switch();
    mem.write(0xFF4D, 0x01);
    assert_eq!(mem.perform_speed_switch(), Speed::Normal);
    assert_eq!(mem.read(0xFF4D), 0x7E);
  }
}
