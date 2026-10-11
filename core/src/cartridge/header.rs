use thiserror::Error;

use super::features::Features;
use super::mapper::MapperType;

#[derive(Error, Debug)]
pub enum HeaderError {
  #[error(
    "Buffer too small: {size} bytes (minimum 0x150 bytes required for header)"
  )]
  BufferTooSmall { size: usize },

  #[error(
    "Buffer size mismatch: {actual} bytes (expected {expected} bytes for {banks} ROM banks)"
  )]
  BufferSizeMismatch {
    actual: usize,
    expected: usize,
    banks: usize,
  },

  #[error("Invalid header checksum")]
  InvalidHeaderChecksum,

  #[error(transparent)]
  RomSize(#[from] RomSizeError),
}

#[derive(Error, Debug)]
pub enum TitleError {
  #[error("Invalid UTF-8 in title: {0}")]
  InvalidUtf8(#[from] std::str::Utf8Error),
}

#[derive(Error, Debug)]
pub enum RomSizeError {
  #[error("Invalid ROM size code: 0x{code:02X}")]
  InvalidCode { code: u8 },
}

#[derive(Error, Debug)]
pub enum RamSizeError {
  #[error("Invalid RAM size code: 0x{code:02X}")]
  InvalidCode { code: u8 },
}

#[derive(Error, Debug)]
pub enum CartridgeTypeError {
  #[error("Invalid cartridge type code: 0x{code:02X}")]
  InvalidCode { code: u8 },
}

#[derive(Error, Debug)]
pub enum DestinationCodeError {
  #[error("Invalid destination code: 0x{code:02X}")]
  InvalidCode { code: u8 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorGameBoy {
  NotSupported,
  Supported,
  Required,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuperGameBoy {
  NotSupported,
  Supported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DestinationCode {
  JapanAndPossiblyOverseas,
  OverseasOnly,
}

/// Size of each ROM bank in bytes (16 KiB)
pub const ROM_BANK_SIZE: usize = 16 * 1024;

/// Size of each RAM bank in bytes (8 KiB)
pub const RAM_BANK_SIZE: usize = 8 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CartridgeHeader<'a> {
  rom: &'a [u8],
}

impl<'a> CartridgeHeader<'a> {
  /// Attempts to create a cartridge header from ROM bytes.
  ///
  /// Validates:
  /// - Buffer is at least 0x150 bytes
  /// - Header checksum is correct
  /// - Buffer size matches declared ROM size
  pub fn try_new(rom: &'a [u8]) -> Result<Self, HeaderError> {
    // Validate minimum buffer size
    if rom.len() < 0x150 {
      return Err(HeaderError::BufferTooSmall { size: rom.len() });
    }

    let header = Self { rom };

    // Verify header checksum
    let mut checksum: u8 = 0;
    for &byte in &rom[0x0134..=0x014C] {
      checksum = checksum.wrapping_sub(byte).wrapping_sub(1);
    }
    if checksum != rom[0x014D] {
      return Err(HeaderError::InvalidHeaderChecksum);
    }

    // Validate ROM size matches declared size
    let rom_banks = header.rom_banks()?;
    let expected = rom_banks * ROM_BANK_SIZE;
    if rom.len() != expected {
      return Err(HeaderError::BufferSizeMismatch {
        actual: rom.len(),
        expected,
        banks: rom_banks,
      });
    }

    Ok(header)
  }

  /// Parses and validates a cartridge header from ROM bytes, panicking on error.
  pub fn new(rom: &'a [u8]) -> Self {
    Self::try_new(rom).expect("Failed to parse cartridge header")
  }

  /// Returns the game title.
  pub fn title(&self) -> Result<&str, TitleError> {
    let start = 0x0134;
    let manufacturer_code = self.manufacturer_code();
    let cgb = self.cgb();

    let max_len = if manufacturer_code.is_some() {
      11
    } else if cgb != ColorGameBoy::NotSupported {
      15
    } else {
      16
    };

    let mut len = 0;
    while len < max_len && self.rom[start + len] != 0 {
      len += 1;
    }

    Ok(str::from_utf8(&self.rom[start..start + len])?)
  }

  /// Returns the manufacturer code if present (CGB games only).
  pub fn manufacturer_code(&self) -> Option<&str> {
    let code_bytes = &self.rom[0x013F..=0x0142];
    if code_bytes.iter().all(u8::is_ascii_uppercase) {
      str::from_utf8(code_bytes).ok()
    } else {
      None
    }
  }

  /// Returns the game version number.
  pub fn version(&self) -> u8 {
    self.rom[0x014C]
  }

  /// Returns the Color Game Boy support level.
  pub fn cgb(&self) -> ColorGameBoy {
    match self.rom[0x0143] {
      0xC0 => ColorGameBoy::Required,
      value if value & 0x80 != 0 => ColorGameBoy::Supported,
      _ => ColorGameBoy::NotSupported,
    }
  }

  /// Returns the Super Game Boy support level.
  pub fn sgb(&self) -> SuperGameBoy {
    match self.rom[0x0146] {
      0x03 => SuperGameBoy::Supported,
      _ => SuperGameBoy::NotSupported,
    }
  }

  /// Returns the destination code.
  pub fn destination_code(
    &self,
  ) -> Result<DestinationCode, DestinationCodeError> {
    match self.rom[0x014A] {
      0x00 => Ok(DestinationCode::JapanAndPossiblyOverseas),
      0x01 => Ok(DestinationCode::OverseasOnly),
      code => Err(DestinationCodeError::InvalidCode { code }),
    }
  }

  /// Parses and returns the number of ROM banks.
  pub fn rom_banks(&self) -> Result<usize, RomSizeError> {
    match self.rom[0x0148] {
      0x00 => Ok(2),
      0x01 => Ok(4),
      0x02 => Ok(8),
      0x03 => Ok(16),
      0x04 => Ok(32),
      0x05 => Ok(64),
      0x06 => Ok(128),
      0x07 => Ok(256),
      0x08 => Ok(512),
      0x52 => Ok(72),
      0x53 => Ok(80),
      0x54 => Ok(96),
      code => Err(RomSizeError::InvalidCode { code }),
    }
  }

  /// Parses and returns the number of RAM banks.
  pub fn ram_banks(&self) -> Result<usize, RamSizeError> {
    match self.rom[0x0149] {
      0x00 => Ok(0),
      0x02 => Ok(1),
      0x03 => Ok(4),
      0x04 => Ok(16),
      0x05 => Ok(8),
      code => Err(RamSizeError::InvalidCode { code }),
    }
  }

  /// Parses and returns the cartridge type (mapper and features).
  pub fn cartridge_type(
    &self,
  ) -> Result<(MapperType, Features), CartridgeTypeError> {
    use Features as F;
    use MapperType as M;

    match self.rom[0x0147] {
      0x00 => Ok((M::None, F::empty())),
      0x01 => Ok((M::MBC1, F::empty())),
      0x02 => Ok((M::MBC1, F::RAM)),
      0x03 => Ok((M::MBC1, F::RAM | F::BATTERY)),
      0x05 => Ok((M::MBC2, F::empty())),
      0x06 => Ok((M::MBC2, F::BATTERY)),
      0x08 => Ok((M::None, F::RAM)),
      0x09 => Ok((M::None, F::RAM | F::BATTERY)),
      0x0B => Ok((M::MMM01, F::empty())),
      0x0C => Ok((M::MMM01, F::RAM)),
      0x0D => Ok((M::MMM01, F::RAM | F::BATTERY)),
      0x0F => Ok((M::MBC3, F::RTC | F::BATTERY)),
      0x10 => Ok((M::MBC3, F::RTC | F::RAM | F::BATTERY)),
      0x11 => Ok((M::MBC3, F::empty())),
      0x12 => Ok((M::MBC3, F::RAM)),
      0x13 => Ok((M::MBC3, F::RAM | F::BATTERY)),
      0x19 => Ok((M::MBC5, F::empty())),
      0x1A => Ok((M::MBC5, F::RAM)),
      0x1B => Ok((M::MBC5, F::RAM | F::BATTERY)),
      0x1C => Ok((M::MBC5, F::RUMBLE)),
      0x1D => Ok((M::MBC5, F::RUMBLE | F::RAM)),
      0x1E => Ok((M::MBC5, F::RUMBLE | F::RAM | F::BATTERY)),
      0x20 => Ok((M::MBC6, F::empty())),
      0x22 => Ok((M::MBC7, F::MOTION_SENSOR | F::RUMBLE | F::RAM | F::BATTERY)),
      0xFC => Ok((M::PocketCamera, F::empty())),
      0xFD => Ok((M::BandaiTama5, F::empty())),
      0xFE => Ok((M::HuC3, F::empty())),
      0xFF => Ok((M::HuC1, F::RAM | F::BATTERY)),
      code => Err(CartridgeTypeError::InvalidCode { code }),
    }
  }

  /// Returns the mapper type.
  pub fn mapper_type(&self) -> Result<MapperType, CartridgeTypeError> {
    Ok(self.cartridge_type()?.0)
  }

  /// Returns the cartridge features.
  pub fn features(&self) -> Result<Features, CartridgeTypeError> {
    Ok(self.cartridge_type()?.1)
  }

  /// Returns the licensee name.
  // Every code is listed explicitly for grep-ability even though old/new
  // licensee schemes reuse names (hence the identical-arms lint).
  #[allow(clippy::match_same_arms)]
  pub fn licensee(&self) -> &str {
    match self.rom[0x014B] {
      0x00 => "none",
      0x01 => "Nintendo",
      0x08 => "Capcom",
      0x09 => "Hot-B",
      0x0A => "Jaleco",
      0x0B => "Coconuts",
      0x0C => "Elite Systems",
      0x13 => "Electronic Arts",
      0x18 => "Hudson Soft",
      0x19 => "ITC Entertainment",
      0x1A => "Yanoman",
      0x1D => "Clary",
      0x1F => "Virgin",
      0x20 => "KSS",
      0x24 => "PCM Complete",
      0x25 => "San-X",
      0x28 => "Kotobuki Systems",
      0x29 => "Seta",
      0x30 => "Infogrames",
      0x31 => "Nintendo",
      0x32 => "Bandai",
      0x33 => match &self.rom[0x0144..0x0146] {
        b"00" => "none",
        b"01" => "Nintendo",
        b"08" => "Capcom",
        b"13" => "Electronic Arts",
        b"18" => "Hudson Soft",
        b"19" => "B-AI",
        b"20" => "KSS",
        b"22" => "POW",
        b"24" => "PCM Complete",
        b"25" => "San-X",
        b"28" => "Kemco Japan",
        b"29" => "Seta",
        b"30" => "Viacom",
        b"31" => "Nintendo",
        b"32" => "Bandai",
        b"33" => "Ocean/Acclaim",
        b"34" => "Konami",
        b"35" => "Hector",
        b"37" => "Taito",
        b"38" => "Hudson",
        b"39" => "Banpresto",
        b"41" => "Ubi Soft",
        b"42" => "Atlus",
        b"44" => "Malibu",
        b"46" => "Angel",
        b"47" => "Bullet-Proof",
        b"49" => "Irem",
        b"50" => "Absolute",
        b"51" => "Acclaim",
        b"52" => "Activision",
        b"53" => "American Sammy",
        b"54" => "Konami",
        b"55" => "Hi Tech Entertainment",
        b"56" => "LJN",
        b"57" => "Matchbox",
        b"58" => "Mattel",
        b"59" => "Milton Bradley",
        b"60" => "Titus",
        b"61" => "Virgin",
        b"64" => "LucasArts",
        b"67" => "Ocean",
        b"69" => "Electronic Arts",
        b"70" => "Infogrames",
        b"71" => "Interplay",
        b"72" => "Broderbund",
        b"73" => "Sculptured",
        b"75" => "SCI",
        b"78" => "THQ",
        b"79" => "Accolade",
        b"80" => "Misawa",
        b"83" => "LOZC",
        b"86" => "Tokuma Shoten Intermedia",
        b"87" => "Tsukuda Original",
        b"91" => "Chunsoft",
        b"92" => "Video System",
        b"93" => "Ocean/Acclaim",
        b"95" => "Varie",
        b"96" => "Yonezawa/S'Pal",
        b"97" => "Kaneko",
        b"99" => "Pack In Soft",
        _ => "Unknown",
      },
      0x34 => "Konami",
      0x35 => "Hector",
      0x38 => "Capcom",
      0x39 => "Banpresto",
      0x3C => "Entertainment Interactive",
      0x3E => "Gremlin",
      0x41 => "Ubisoft",
      0x42 => "Atlus",
      0x44 => "Malibu",
      0x46 => "Angel",
      0x47 => "Spectrum Holoby",
      0x49 => "Irem",
      0x4A => "Virgin",
      0x4D => "Malibu",
      0x4F => "U.S. Gold",
      0x50 => "Absolute",
      0x51 => "Acclaim",
      0x52 => "Activision",
      0x53 => "American Sammy",
      0x54 => "Gametek",
      0x55 => "Park Place",
      0x56 => "LJN",
      0x57 => "Matchbox",
      0x59 => "Milton Bradley",
      0x5A => "Mindscape",
      0x5B => "Romstar",
      0x5C => "Naxat Soft",
      0x5D => "Tradewest",
      0x60 => "Titus",
      0x61 => "Virgin",
      0x67 => "Ocean",
      0x69 => "Electronic Arts",
      0x6E => "Elite Systems",
      0x6F => "Electro Brain",
      0x70 => "Infogrames",
      0x71 => "Interplay",
      0x72 => "Broderbund",
      0x73 => "Sculptured Soft",
      0x75 => "The Sales Curve",
      0x78 => "THQ",
      0x79 => "Accolade",
      0x7A => "Triffix Entertainment",
      0x7C => "Microprose",
      0x7F => "Kemco",
      0x80 => "Misawa Entertainment",
      0x83 => "LOZC",
      0x86 => "Tokuma Shoten Intermedia",
      0x8B => "Bullet-Proof Software",
      0x8C => "Vic Tokai",
      0x8E => "Ape",
      0x8F => "I'Max",
      0x91 => "Chunsoft",
      0x92 => "Video System",
      0x93 => "Tsuburava",
      0x95 => "Varie",
      0x96 => "Yonezawa/S'Pal",
      0x97 => "Kaneko",
      0x99 => "Arc",
      0x9A => "Nihon Bussan",
      0x9B => "Tecmo",
      0x9C => "Imagineer",
      0x9D => "Banpresto",
      0x9F => "Nova",
      0xA1 => "Hori Electric",
      0xA2 => "Bandai",
      0xA4 => "Konami",
      0xA6 => "Kawada",
      0xA7 => "Takara",
      0xA9 => "Technos Japan",
      0xAA => "Broderbund",
      0xAC => "Toei Animation",
      0xAD => "Toho",
      0xAF => "Namco",
      0xB0 => "Acclaim",
      0xB1 => "ASCII or Nexoft",
      0xB2 => "Bandai",
      0xB4 => "Enix",
      0xB6 => "HAL",
      0xB7 => "SNK",
      0xB9 => "Pony Canyon",
      0xBA => "Culture Brain",
      0xBB => "Sunsoft",
      0xBD => "Sony Imagesoft",
      0xBF => "Sammy",
      0xC0 => "Taito",
      0xC2 => "Kemco",
      0xC3 => "Squaresoft",
      0xC4 => "Tokuma Shoten Intermedia",
      0xC5 => "Data East",
      0xC6 => "Tonkin House",
      0xC8 => "Koei",
      0xC9 => "UFL",
      0xCA => "Ultra",
      0xCB => "Vap",
      0xCC => "Use",
      0xCD => "Meldac",
      0xCE => "Pony Canyon",
      0xCF => "Angel",
      0xD0 => "Taito",
      0xD1 => "Sofel",
      0xD2 => "Quest",
      0xD3 => "Sigma Enterprises",
      0xD4 => "Ask Kodansha",
      0xD6 => "Naxat Soft",
      0xD7 => "Copya Systems",
      0xD9 => "Banpresto",
      0xDA => "Tomy",
      0xDB => "LJN",
      0xDD => "NCS",
      0xDE => "Human",
      0xDF => "Altron",
      0xE0 => "Jaleco",
      0xE1 => "Towachiki",
      0xE2 => "Uutaka",
      0xE3 => "Varie",
      0xE5 => "Epoch",
      0xE7 => "Athena",
      0xE8 => "Asmik",
      0xE9 => "Natsume",
      0xEA => "King Records",
      0xEB => "Atlus",
      0xEC => "Epic/Sony Records",
      0xEE => "IGS",
      0xF0 => "A Wave",
      0xF3 => "Extreme Entertainment",
      0xFF => "LJN",
      _ => "Unknown",
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  /// Builds a zeroed ROM with the given number of 16 KiB banks. No logo is stored;
  /// logo enforcement was removed (homebrew and test ROMs often lack one).
  fn synthetic_rom(banks: usize) -> Vec<u8> {
    vec![0u8; banks * ROM_BANK_SIZE]
  }

  /// Fixes up the header checksum so `try_new` accepts the ROM.
  fn with_checksum(mut rom: Vec<u8>) -> Vec<u8> {
    let mut checksum: u8 = 0;
    for &byte in &rom[0x0134..=0x014C] {
      checksum = checksum.wrapping_sub(byte).wrapping_sub(1);
    }
    rom[0x014D] = checksum;
    rom
  }

  #[test]
  fn tetris_works() {
    let mut rom = synthetic_rom(2);
    rom[0x0134..0x013A].copy_from_slice(b"TETRIS");
    rom[0x014B] = 0x01; // Nintendo (old licensee code)
    rom[0x014C] = 0x01; // version
    let rom = with_checksum(rom);
    let header = CartridgeHeader::new(&rom);

    assert_eq!(header.title().unwrap(), "TETRIS");
    assert_eq!(header.manufacturer_code(), None);
    assert_eq!(header.licensee(), "Nintendo");
    assert_eq!(header.version(), 1);
    assert_eq!(header.cgb(), ColorGameBoy::NotSupported);
    assert_eq!(header.sgb(), SuperGameBoy::NotSupported);
    assert_eq!(header.mapper_type().unwrap(), MapperType::None);
    assert_eq!(header.features().unwrap(), Features::empty());
    assert_eq!(header.rom_banks().unwrap(), 2);
    assert_eq!(header.ram_banks().unwrap(), 0);
    assert_eq!(
      header.destination_code().unwrap(),
      DestinationCode::JapanAndPossiblyOverseas
    );
  }

  #[test]
  fn aladdin_works() {
    let mut rom = synthetic_rom(64);
    rom[0x0134..0x013B].copy_from_slice(b"ALADDIN");
    rom[0x013F..0x0143].copy_from_slice(b"BADP");
    rom[0x0143] = 0xC0; // CGB required
    rom[0x0144..0x0146].copy_from_slice(b"41"); // Ubi Soft (new licensee)
    rom[0x0147] = 0x19; // MBC5
    rom[0x0148] = 0x05; // 64 banks
    rom[0x014A] = 0x01; // overseas
    rom[0x014B] = 0x33; // new licensee marker
    let rom = with_checksum(rom);
    let header = CartridgeHeader::new(&rom);

    assert_eq!(header.title().unwrap(), "ALADDIN");
    assert_eq!(header.manufacturer_code(), Some("BADP"));
    assert_eq!(header.licensee(), "Ubi Soft");
    assert_eq!(header.version(), 0);
    assert_eq!(header.cgb(), ColorGameBoy::Required);
    assert_eq!(header.sgb(), SuperGameBoy::NotSupported);
    assert_eq!(header.mapper_type().unwrap(), MapperType::MBC5);
    assert_eq!(header.features().unwrap(), Features::empty());
    assert_eq!(header.rom_banks().unwrap(), 64);
    assert_eq!(header.ram_banks().unwrap(), 0);
    assert_eq!(
      header.destination_code().unwrap(),
      DestinationCode::OverseasOnly
    );
  }

  #[test]
  fn zelda_dx_works() {
    let mut rom = synthetic_rom(64);
    rom[0x0134..0x0139].copy_from_slice(b"ZELDA");
    rom[0x014B] = 0x01; // Nintendo (old licensee code)
    rom[0x014C] = 0x01; // version
    rom[0x0143] = 0x80; // CGB supported
    rom[0x0146] = 0x03; // SGB supported
    rom[0x0147] = 0x1B; // MBC5 + RAM + battery
    rom[0x0148] = 0x05; // 64 banks
    rom[0x0149] = 0x03; // 4 RAM banks
    rom[0x014A] = 0x01; // overseas
    let rom = with_checksum(rom);
    let header = CartridgeHeader::new(&rom);

    assert_eq!(header.title().unwrap(), "ZELDA");
    assert_eq!(header.manufacturer_code(), None);
    assert_eq!(header.licensee(), "Nintendo");
    assert_eq!(header.version(), 1);
    assert_eq!(header.cgb(), ColorGameBoy::Supported);
    assert_eq!(header.sgb(), SuperGameBoy::Supported);
    assert_eq!(header.mapper_type().unwrap(), MapperType::MBC5);
    assert_eq!(
      header.features().unwrap(),
      Features::RAM | Features::BATTERY
    );
    assert_eq!(header.rom_banks().unwrap(), 64);
    assert_eq!(header.ram_banks().unwrap(), 4);
    assert_eq!(
      header.destination_code().unwrap(),
      DestinationCode::OverseasOnly
    );
  }

  #[test]
  fn pokemon_red_works() {
    let mut rom = synthetic_rom(64);
    rom[0x0134..0x013F].copy_from_slice(b"POKEMON RED");
    rom[0x014B] = 0x01; // Nintendo (old licensee code)
    rom[0x0146] = 0x03; // SGB supported
    rom[0x0147] = 0x13; // MBC3 + RAM + battery
    rom[0x0148] = 0x05; // 64 banks
    rom[0x0149] = 0x03; // 4 RAM banks
    rom[0x014A] = 0x01; // overseas
    let rom = with_checksum(rom);
    let header = CartridgeHeader::new(&rom);

    assert_eq!(header.title().unwrap(), "POKEMON RED");
    assert_eq!(header.manufacturer_code(), None);
    assert_eq!(header.licensee(), "Nintendo");
    assert_eq!(header.version(), 0);
    assert_eq!(header.cgb(), ColorGameBoy::NotSupported);
    assert_eq!(header.sgb(), SuperGameBoy::Supported);
    assert_eq!(header.mapper_type().unwrap(), MapperType::MBC3);
    assert_eq!(
      header.features().unwrap(),
      Features::RAM | Features::BATTERY
    );
    assert_eq!(header.rom_banks().unwrap(), 64);
    assert_eq!(header.ram_banks().unwrap(), 4);
    assert_eq!(
      header.destination_code().unwrap(),
      DestinationCode::OverseasOnly
    );
  }

  #[test]
  fn pokemon_yellow_works() {
    let mut rom = synthetic_rom(64);
    rom[0x0134..0x0142].copy_from_slice(b"POKEMON YELLOW");
    rom[0x014B] = 0x01; // Nintendo (old licensee code)
    rom[0x0143] = 0x80; // CGB supported
    rom[0x0146] = 0x03; // SGB supported
    rom[0x0147] = 0x1B; // MBC5 + RAM + battery
    rom[0x0148] = 0x05; // 64 banks
    rom[0x0149] = 0x03; // 4 RAM banks
    rom[0x014A] = 0x01; // overseas
    let rom = with_checksum(rom);
    let header = CartridgeHeader::new(&rom);

    assert_eq!(header.title().unwrap(), "POKEMON YELLOW");
    assert_eq!(header.manufacturer_code(), None);
    assert_eq!(header.licensee(), "Nintendo");
    assert_eq!(header.version(), 0);
    assert_eq!(header.cgb(), ColorGameBoy::Supported);
    assert_eq!(header.sgb(), SuperGameBoy::Supported);
    assert_eq!(header.mapper_type().unwrap(), MapperType::MBC5);
    assert_eq!(
      header.features().unwrap(),
      Features::RAM | Features::BATTERY
    );
    assert_eq!(header.rom_banks().unwrap(), 64);
    assert_eq!(header.ram_banks().unwrap(), 4);
    assert_eq!(
      header.destination_code().unwrap(),
      DestinationCode::OverseasOnly
    );
  }

  #[test]
  fn pokemon_silver_works() {
    let mut rom = synthetic_rom(128);
    rom[0x0134..0x013F].copy_from_slice(b"POKEMON_SLV");
    rom[0x013F..0x0143].copy_from_slice(b"AAXE");
    rom[0x0143] = 0x80; // CGB supported
    rom[0x0144..0x0146].copy_from_slice(b"01"); // Nintendo (new licensee)
    rom[0x0146] = 0x03; // SGB supported
    rom[0x0147] = 0x10; // MBC3 + RTC + RAM + battery
    rom[0x0148] = 0x06; // 128 banks
    rom[0x0149] = 0x03; // 4 RAM banks
    rom[0x014A] = 0x01; // overseas
    rom[0x014B] = 0x33; // new licensee marker
    let rom = with_checksum(rom);
    let header = CartridgeHeader::new(&rom);

    assert_eq!(header.title().unwrap(), "POKEMON_SLV");
    assert_eq!(header.manufacturer_code(), Some("AAXE"));
    assert_eq!(header.licensee(), "Nintendo");
    assert_eq!(header.version(), 0);
    assert_eq!(header.cgb(), ColorGameBoy::Supported);
    assert_eq!(header.sgb(), SuperGameBoy::Supported);
    assert_eq!(header.mapper_type().unwrap(), MapperType::MBC3);
    assert_eq!(
      header.features().unwrap(),
      Features::RTC | Features::RAM | Features::BATTERY
    );
    assert_eq!(header.rom_banks().unwrap(), 128);
    assert_eq!(header.ram_banks().unwrap(), 4);
    assert_eq!(
      header.destination_code().unwrap(),
      DestinationCode::OverseasOnly
    );
  }

  #[test]
  fn pokemon_crystal_works() {
    let mut rom = synthetic_rom(128);
    rom[0x0134..0x013E].copy_from_slice(b"PM_CRYSTAL");
    rom[0x013F..0x0143].copy_from_slice(b"BYTE");
    rom[0x0143] = 0xC0; // CGB required
    rom[0x0144..0x0146].copy_from_slice(b"01"); // Nintendo (new licensee)
    rom[0x014C] = 0x01; // version
    rom[0x0147] = 0x10; // MBC3 + RTC + RAM + battery
    rom[0x0148] = 0x06; // 128 banks
    rom[0x0149] = 0x03; // 4 RAM banks
    rom[0x014A] = 0x01; // overseas
    rom[0x014B] = 0x33; // new licensee marker
    let rom = with_checksum(rom);
    let header = CartridgeHeader::new(&rom);

    assert_eq!(header.title().unwrap(), "PM_CRYSTAL");
    assert_eq!(header.manufacturer_code(), Some("BYTE"));
    assert_eq!(header.licensee(), "Nintendo");
    assert_eq!(header.version(), 1);
    assert_eq!(header.cgb(), ColorGameBoy::Required);
    assert_eq!(header.sgb(), SuperGameBoy::NotSupported);
    assert_eq!(header.mapper_type().unwrap(), MapperType::MBC3);
    assert_eq!(
      header.features().unwrap(),
      Features::RTC | Features::RAM | Features::BATTERY
    );
    assert_eq!(header.rom_banks().unwrap(), 128);
    assert_eq!(header.ram_banks().unwrap(), 4);
    assert_eq!(
      header.destination_code().unwrap(),
      DestinationCode::OverseasOnly
    );
  }
}
