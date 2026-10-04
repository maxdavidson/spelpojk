/// Game Boy Memory Management Unit (MMU)
///
/// Memory Map (DMG):
/// 0x0000-0x3FFF: ROM Bank 0 (16 KiB, fixed)
/// 0x4000-0x7FFF: ROM Bank 1-N (16 KiB, switchable via mapper)
/// 0x8000-0x9FFF: VRAM (8 KiB, Video RAM)
/// 0xA000-0xBFFF: External RAM (8 KiB, in cartridge, switchable)
/// 0xC000-0xCFFF: WRAM Bank 0 (4 KiB, Work RAM)
/// 0xD000-0xDFFF: WRAM Bank 1 (4 KiB, fixed)
/// 0xE000-0xFDFF: Echo RAM (mirror of 0xC000-0xDDFF)
/// 0xFE00-0xFE9F: OAM (Object Attribute Memory, 160 bytes)
/// 0xFEA0-0xFEFF: Not usable (returns 0xFF)
/// 0xFF00-0xFF7F: I/O Registers (128 bytes)
/// 0xFF80-0xFFFE: HRAM (High RAM, 127 bytes)
/// 0xFFFF: IE Register (Interrupt Enable)
use crate::cartridge::Cartridge;

pub struct MMU {
  /// Cartridge
  pub(crate) cartridge: Cartridge<'static>,

  /// Video RAM (8 KiB)
  vram: [u8; 0x2000],

  /// Work RAM Bank 0 (4 KiB) - always accessible
  wram_bank_0: [u8; 0x1000],

  /// Work RAM Bank 1 (4 KiB, fixed on DMG)
  wram_bank_1: [u8; 0x1000],

  /// Object Attribute Memory (160 bytes for 40 sprites)
  oam: [u8; 0xA0],

  /// I/O Registers (0xFF00-0xFF7F)
  io_registers: [u8; 0x80],

  /// High RAM (127 bytes, fast internal RAM)
  hram: [u8; 0x7F],

  /// Interrupt Enable register (0xFFFF)
  ie_register: u8,

  /// Boot ROM enabled flag
  boot_rom_enabled: bool,
}

impl MMU {
  pub fn read(&self, address: u16) -> u8 {
    match address {
      // Cartridge ROM
      0x0000..=0x7FFF => self.cartridge.read_rom(address),

      // VRAM
      0x8000..=0x9FFF => self.vram[(address & 0x1FFF) as usize],

      // Cartridge RAM
      0xA000..=0xBFFF => self.cartridge.read_ram(address),

      // WRAM Bank 0
      0xC000..=0xCFFF => self.wram_bank_0[(address & 0x0FFF) as usize],

      // WRAM Bank 1 (fixed on DMG)
      0xD000..=0xDFFF => self.wram_bank_1[(address & 0x0FFF) as usize],

      // Echo RAM (mirror of 0xC000-0xDDFF)
      0xE000..=0xFDFF => {
        let mirror_address = address - 0x2000;
        self.read(mirror_address)
      }

      // OAM (Object Attribute Memory)
      0xFE00..=0xFE9F => self.oam[(address & 0xFF) as usize],

      // Not usable
      0xFEA0..=0xFEFF => 0xFF,

      // I/O Registers
      0xFF00..=0xFF7F => {
        let offset = (address & 0x7F) as usize;
        self.io_registers[offset]
      }

      // HRAM
      0xFF80..=0xFFFE => self.hram[(address & 0x7F) as usize],

      // Interrupt Enable register
      0xFFFF => self.ie_register,
    }
  }

  pub fn write(&mut self, address: u16, value: u8) {
    match address {
      // Cartridge ROM
      0x0000..=0x7FFF => {
        self.cartridge.write_rom(address, value);
      }

      // VRAM
      0x8000..=0x9FFF => {
        self.vram[(address & 0x1FFF) as usize] = value;
      }

      // Cartridge RAM
      0xA000..=0xBFFF => {
        self.cartridge.write_ram(address, value);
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
        let mirror_address = address - 0x2000;
        self.write(mirror_address, value);
      }

      // OAM (Object Attribute Memory)
      0xFE00..=0xFE9F => {
        self.oam[(address & 0xFF) as usize] = value;
      }

      // Not usable (writes ignored)
      0xFEA0..=0xFEFF => {}

      // I/O Registers
      0xFF00..=0xFF7F => {
        let offset = (address & 0x7F) as usize;
        match address {
          0xFF50 => {
            // Boot ROM disable
            if value != 0 {
              self.boot_rom_enabled = false;
            }
          }
          _ => self.io_registers[offset] = value,
        }
      }

      // HRAM
      0xFF80..=0xFFFE => {
        self.hram[(address & 0x7F) as usize] = value;
      }

      // Interrupt Enable register
      0xFFFF => {
        self.ie_register = value;
      }
    }
  }
}
