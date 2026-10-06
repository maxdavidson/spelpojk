/// Plain memory: VRAM, WRAM, OAM, HRAM, miscellaneous I/O, and the
/// interrupt registers.
///
/// Address ranges owned by devices (cartridge, APU, timer, serial) are
/// routed by the bus and never reach here.
pub(crate) struct Memory {
  /// Video RAM (8 KiB)
  pub(crate) vram: [u8; 0x2000],

  /// Work RAM Bank 0 (4 KiB) - always accessible
  pub(crate) wram_bank_0: [u8; 0x1000],

  /// Work RAM Bank 1 (4 KiB, fixed on DMG)
  pub(crate) wram_bank_1: [u8; 0x1000],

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
  pub fn new() -> Self {
    Self {
      vram: [0u8; 0x2000],
      wram_bank_0: [0u8; 0x1000],
      wram_bank_1: [0u8; 0x1000],
      oam: [0u8; 0xA0],
      io: [0u8; 0x80],
      hram: [0u8; 0x7F],
      ie: 0,
    }
  }

  pub fn read(&self, address: u16) -> u8 {
    match address {
      // VRAM
      0x8000..=0x9FFF => self.vram[(address & 0x1FFF) as usize],

      // WRAM Bank 0
      0xC000..=0xCFFF => self.wram_bank_0[(address & 0x0FFF) as usize],

      // WRAM Bank 1 (fixed on DMG)
      0xD000..=0xDFFF => self.wram_bank_1[(address & 0x0FFF) as usize],

      // Echo RAM (mirror of 0xC000-0xDDFF)
      0xE000..=0xFDFF => self.read(address - 0x2000),

      // OAM (Object Attribute Memory)
      0xFE00..=0xFE9F => self.oam[(address & 0xFF) as usize],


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
      // VRAM
      0x8000..=0x9FFF => {
        self.vram[(address & 0x1FFF) as usize] = value;
      }

      // WRAM Bank 0
      0xC000..=0xCFFF => {
        self.wram_bank_0[(address & 0x0FFF) as usize] = value;
      }

      // WRAM Bank 1 (fixed on DMG)
      0xD000..=0xDFFF => {
        self.wram_bank_1[(address & 0x0FFF) as usize] = value;
      }

      // Echo RAM (mirror of 0xC000-0xDDFF)
      0xE000..=0xFDFF => {
        self.write(address - 0x2000, value);
      }

      // OAM (Object Attribute Memory)
      0xFE00..=0xFE9F => {
        self.oam[(address & 0xFF) as usize] = value;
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
