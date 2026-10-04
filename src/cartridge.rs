use std::{
  borrow::{Cow, ToOwned},
  ops::{Index, IndexMut},
};

use arbitrary_int::{prelude::Integer, u13, u15};
use thiserror::Error;

mod features;
mod header;
mod mapper;

pub use features::*;
pub use header::*;
pub use mapper::*;

/// Unified error type for cartridge operations
#[derive(Error, Debug)]
pub enum CartridgeError {
  #[error(transparent)]
  Header(#[from] HeaderError),

  #[error(transparent)]
  RomSize(#[from] RomSizeError),

  #[error(transparent)]
  RamSize(#[from] RamSizeError),

  #[error(transparent)]
  CartridgeType(#[from] CartridgeTypeError),

  #[error(transparent)]
  Mapper(#[from] MapperError),
}

type RamBank = [u8; RAM_BANK_SIZE];
type RomBank = [u8; ROM_BANK_SIZE];

trait Chunked {
  type Item;
  type Container<T: ?Sized + ToOwned>;
  fn chunked<const N: usize>(self) -> Self::Container<[[Self::Item; N]]>;
}

impl<T> Chunked for Box<[T]> {
  type Item = T;
  type Container<T2: ?Sized + ToOwned> = Box<T2>;

  fn chunked<const N: usize>(self) -> Box<[[T; N]]> {
    let slice = Box::leak(self);
    // SAFETY: we already checked the buffer len
    let (chunks, rem) = slice.as_chunks_mut();
    assert!(rem.is_empty(), "There should be no remainder!");
    // SAFETY: the original box was consumed by Box::leak
    unsafe { Box::from_raw(chunks) }
  }
}

impl<'a, E> Chunked for Cow<'a, [E]>
where
  E: Clone,
  [E]: ToOwned,
  <[E] as ToOwned>::Owned: Into<Box<[E]>>,
{
  type Item = E;
  type Container<T2: ?Sized + ToOwned> = Cow<'a, T2>;

  fn chunked<const N: usize>(self) -> Cow<'a, [[E; N]]> {
    match self {
      Cow::Borrowed(slice) => {
        let (chunks, rem) = slice.as_chunks();
        assert!(rem.is_empty(), "There should be no remainder!");
        Cow::Borrowed(chunks)
      }

      Cow::Owned(vec) => {
        let boxed = vec.into_boxed_slice();
        let slice = Box::leak(boxed);
        let (chunks, rem) = slice.as_chunks_mut();
        assert!(rem.is_empty(), "There should be no remainder!");
        let new_boxed: Box<[[E; N]]> = unsafe { Box::from_raw(chunks) };
        Cow::Owned(new_boxed.into())
      }
    }
  }
}

// struct RomBanks<'a>(Cow<'a, [RomBank]>);

// impl<'a> RomBanks<'a> {
//   pub fn try_new(rom: impl Into<Cow<'a, [u8]>>) -> Result<Self, ()> {
//     let rom = rom.into();

//     if rom.len() % ROM_BANK_SIZE != 0 {
//       return Err(());
//     }

//     let rom_banks = match rom {
//       Cow::Borrowed(slice) => {
//         // SAFETY: we already checked the buffer len
//         let chunks = unsafe { slice.as_chunks_unchecked() };
//         Cow::Borrowed(chunks)
//       }

//       Cow::Owned(boxed) => {
//         let slice = Box::leak(boxed.into_boxed_slice());
//         // SAFETY: we already checked the buffer len
//         let chunks = unsafe { slice.as_chunks_unchecked_mut() };
//         // SAFETY: the original box was consumed by Box::leak
//         let new_boxed: Box<[RomBank]> = unsafe { Box::from_raw(chunks) };
//         Cow::Owned(new_boxed.into())
//       }
//     };

//     Ok(Self(rom_banks))
//   }
// }

pub struct Cartridge<'a> {
  rom: Cow<'a, [u8]>,
  ram: Box<[RamBank]>,
  mapper: AnyMapper,
}

impl<'a> Cartridge<'a> {
  pub fn try_new(
    rom: impl Into<Cow<'a, [u8]>>,
  ) -> Result<Self, CartridgeError> {
    let rom = rom.into();
    let header = CartridgeHeader::try_new(&rom)?;

    let ram = vec![0; RAM_BANK_SIZE * header.ram_banks()?]
      .into_boxed_slice()
      .chunked();

    let mapper = AnyMapper::try_new(header.mapper_type()?)?;

    Ok(Self { rom, ram, mapper })
  }
}

impl Cartridge<'_> {
  pub fn header(&self) -> CartridgeHeader<'_> {
    CartridgeHeader::try_new(&self.rom)
      .expect("Failed to parse cartridge header")
  }

  pub fn read_rom(&self, address: u16) -> u8 {
    debug_assert!(
      matches!(address, 0x0000..=0x7FFF),
      "Invalid cartridge ROM address: 0x{address:04X}"
    );

    // ROM: 0x0000-0x7FFF (mask to 32 KiB)
    let offset = u15::masked_new(address);
    self.mapper.read_rom(&self.rom, offset)
  }

  pub fn read_ram(&self, address: u16) -> u8 {
    debug_assert!(
      matches!(address, 0xA000..=0xBFFF),
      "Invalid cartridge RAM address: 0x{address:04X}"
    );

    // RAM: 0xA000-0xBFFF (mask to 8 KiB)
    let offset = u13::masked_new(address);
    self.mapper.read_ram(&self.ram, offset)
  }

  pub fn write_rom(&mut self, address: u16, value: u8) {
    debug_assert!(
      matches!(address, 0x0000..=0x7FFF),
      "Invalid cartridge ROM address: 0x{address:04X}"
    );

    // ROM: 0x0000-0x7FFF (mask to 32 KiB)
    let offset = u15::masked_new(address);
    self.mapper.write_rom(offset, value);
  }

  pub fn write_ram(&mut self, address: u16, value: u8) {
    debug_assert!(
      matches!(address, 0xA000..=0xBFFF),
      "Invalid cartridge RAM address: 0x{address:04X}"
    );

    // RAM: 0xA000-0xBFFF (mask to 8 KiB)
    let offset = u13::masked_new(address);
    self.mapper.write_ram(&mut self.ram, offset, value);
  }
}
