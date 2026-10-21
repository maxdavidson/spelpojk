//! Errors across the bridge.
//!
//! A bridge call that fails returns a [`BridgeError`]. At the boundary it
//! becomes a JS `EngineError` (`src/js/errors.js`): an `Error` with a stable
//! `code` to branch on and a `details` object holding the values behind the
//! message. The stack is taken where the bridge throws, inside the failed call.
//!
//! Every core error type has a `From` impl here, and each wrapper delegates to
//! what it wraps, so the code names the innermost cause. The codes are listed
//! in `wasm/README.md`.

use spelpojk_core::{
  CartridgeError, CartridgeTypeError, DestinationCodeError, HeaderError,
  MapperError, RamSizeError, RomSizeError, SaveStateError, SystemMode,
  TitleError,
};
use wasm_bindgen::prelude::*;

use crate::mapper_name;

/// A failed bridge call, before it becomes a JS `EngineError`.
#[derive(Debug)]
pub struct BridgeError {
  code: &'static str,
  message: String,
  details: Vec<(&'static str, Detail)>,
}

impl BridgeError {
  fn new(code: &'static str, message: String) -> Self {
    Self {
      code,
      message,
      details: Vec::new(),
    }
  }

  /// Adds one named value to `details`.
  fn with(mut self, key: &'static str, value: impl Into<Detail>) -> Self {
    self.details.push((key, value.into()));
    self
  }
}

/// One value in `details`: a number, or a name such as a field or a mode.
#[derive(Debug, PartialEq, Eq)]
pub enum Detail {
  Number(u32),
  Text(&'static str),
}

impl From<u8> for Detail {
  fn from(value: u8) -> Self {
    Self::Number(u32::from(value))
  }
}

impl From<u16> for Detail {
  fn from(value: u16) -> Self {
    Self::Number(u32::from(value))
  }
}

impl From<u32> for Detail {
  fn from(value: u32) -> Self {
    Self::Number(value)
  }
}

impl From<usize> for Detail {
  fn from(value: usize) -> Self {
    // Saturates: no ROM or save state is anywhere near 4 GiB.
    Self::Number(u32::try_from(value).unwrap_or(u32::MAX))
  }
}

impl From<&'static str> for Detail {
  fn from(value: &'static str) -> Self {
    Self::Text(value)
  }
}

impl From<BridgeError> for JsValue {
  fn from(error: BridgeError) -> Self {
    let entries = js_sys::Array::new_typed();
    for (key, value) in error.details {
      let pair = js_sys::ArrayTuple::new2(
        &js_sys::JsString::from(key),
        &JsValue::from(value),
      );
      entries.push(&pair);
    }
    EngineError::new(error.code, &error.message, &entries).into()
  }
}

impl From<Detail> for JsValue {
  fn from(detail: Detail) -> Self {
    match detail {
      Detail::Number(number) => Self::from(number),
      Detail::Text(text) => Self::from_str(text),
    }
  }
}

impl From<spelpojk_core::EngineError> for BridgeError {
  fn from(error: spelpojk_core::EngineError) -> Self {
    match error {
      spelpojk_core::EngineError::Rom(error) => error.into(),
    }
  }
}

impl From<CartridgeError> for BridgeError {
  fn from(error: CartridgeError) -> Self {
    match error {
      CartridgeError::Header(error) => error.into(),
      CartridgeError::RomSize(error) => error.into(),
      CartridgeError::RamSize(error) => error.into(),
      CartridgeError::CartridgeType(error) => error.into(),
      CartridgeError::Mapper(error) => error.into(),
    }
  }
}

impl From<HeaderError> for BridgeError {
  fn from(error: HeaderError) -> Self {
    let message = error.to_string();
    match error {
      HeaderError::BufferTooSmall { size } => {
        Self::new("rom.too-short", message).with("size", size)
      }
      HeaderError::BufferSizeMismatch {
        actual,
        expected,
        banks,
      } => Self::new("rom.size-mismatch", message)
        .with("actual", actual)
        .with("expected", expected)
        .with("banks", banks),
      HeaderError::InvalidHeaderChecksum => {
        Self::new("rom.bad-checksum", message)
      }
      HeaderError::RomSize(error) => error.into(),
    }
  }
}

impl From<RomSizeError> for BridgeError {
  fn from(error: RomSizeError) -> Self {
    let message = error.to_string();
    match error {
      RomSizeError::InvalidCode { code } => {
        Self::new("rom.unknown-rom-size", message).with("byte", code)
      }
    }
  }
}

impl From<RamSizeError> for BridgeError {
  fn from(error: RamSizeError) -> Self {
    let message = error.to_string();
    match error {
      RamSizeError::InvalidCode { code } => {
        Self::new("rom.unknown-ram-size", message).with("byte", code)
      }
    }
  }
}

impl From<CartridgeTypeError> for BridgeError {
  fn from(error: CartridgeTypeError) -> Self {
    let message = error.to_string();
    match error {
      CartridgeTypeError::InvalidCode { code } => {
        Self::new("rom.unknown-cartridge-type", message).with("byte", code)
      }
    }
  }
}

impl From<DestinationCodeError> for BridgeError {
  fn from(error: DestinationCodeError) -> Self {
    let message = error.to_string();
    match error {
      DestinationCodeError::InvalidCode { code } => {
        Self::new("rom.unknown-destination", message).with("byte", code)
      }
    }
  }
}

impl From<MapperError> for BridgeError {
  fn from(error: MapperError) -> Self {
    let message = error.to_string();
    match error {
      MapperError::NotImplemented { mapper } => {
        Self::new("rom.unsupported-mapper", message)
          .with("mapper", mapper_name(mapper))
      }
    }
  }
}

impl From<TitleError> for BridgeError {
  fn from(error: TitleError) -> Self {
    let message = error.to_string();
    match error {
      TitleError::InvalidUtf8(error) => Self::new("rom.invalid-title", message)
        .with("validUpTo", error.valid_up_to()),
    }
  }
}

impl From<SaveStateError> for BridgeError {
  fn from(error: SaveStateError) -> Self {
    let message = error.to_string();
    match error {
      SaveStateError::TooShort { len, needed } => {
        Self::new("save.too-short", message)
          .with("len", len)
          .with("needed", needed)
      }
      SaveStateError::BadMagic { magic, expected } => {
        Self::new("save.bad-magic", message)
          .with("magic", magic)
          .with("expected", expected)
      }
      SaveStateError::UnsupportedVersion { found, expected } => {
        Self::new("save.unsupported-version", message)
          .with("found", found)
          .with("expected", expected)
      }
      SaveStateError::LengthMismatch { declared, len } => {
        Self::new("save.length-mismatch", message)
          .with("declared", declared)
          .with("len", len)
      }
      SaveStateError::Decode(_) => Self::new("save.corrupt", message),
      SaveStateError::TrailingBytes { extra } => {
        Self::new("save.trailing-bytes", message).with("extra", extra)
      }
      SaveStateError::RomMismatch { found, expected } => {
        Self::new("save.rom-mismatch", message)
          .with("found", found)
          .with("expected", expected)
      }
      SaveStateError::MapperMismatch => {
        Self::new("save.mapper-mismatch", message)
      }
      SaveStateError::ModeMismatch { found, expected } => {
        Self::new("save.mode-mismatch", message)
          .with("found", mode_name(found))
          .with("expected", mode_name(expected))
      }
      SaveStateError::Invalid { field } => {
        Self::new("save.invalid-field", message).with("field", field)
      }
      SaveStateError::Encode(_) => Self::new("save.encode-failed", message),
      SaveStateError::BodyTooLarge { len } => {
        Self::new("save.too-large", message).with("len", len)
      }
    }
  }
}

fn mode_name(mode: SystemMode) -> &'static str {
  match mode {
    SystemMode::Dmg => "dmg",
    SystemMode::Cgb => "cgb",
  }
}

/// The JS class in `src/js/errors.js`.
#[wasm_bindgen(module = "/src/js/errors.js")]
extern "C" {
  #[wasm_bindgen(extends = js_sys::Error)]
  type EngineError;

  #[wasm_bindgen(constructor)]
  fn new(
    code: &str,
    message: &str,
    entries: &js_sys::Array<js_sys::ArrayTuple<(js_sys::JsString, JsValue)>>,
  ) -> EngineError;
}

#[cfg(test)]
mod tests {
  use spelpojk_core::{
    CartridgeError, HeaderError, MapperError, MapperType, RomSizeError,
    SaveStateError, SystemMode,
  };

  use super::{BridgeError, Detail};

  #[test]
  fn a_wrapped_error_keeps_the_code_of_its_innermost_cause() {
    let error = BridgeError::from(spelpojk_core::EngineError::Rom(
      CartridgeError::Header(HeaderError::RomSize(RomSizeError::InvalidCode {
        code: 0x09,
      })),
    ));
    assert_eq!(error.code, "rom.unknown-rom-size");
    assert_eq!(error.details, [("byte", Detail::Number(0x09))]);
  }

  #[test]
  fn the_core_error_for_a_short_rom_is_too_short() {
    let error = BridgeError::from(
      spelpojk_core::Engine::new(vec![0_u8; 16]).err().unwrap(),
    );
    assert_eq!(error.code, "rom.too-short");
    assert_eq!(error.details, [("size", Detail::Number(16))]);
    assert_eq!(
      error.message,
      "Buffer too small: 16 bytes (minimum 0x150 bytes required for header)"
    );
  }

  #[test]
  fn a_state_that_is_not_one_names_its_magic() {
    let error = spelpojk_core::SaveState::load_from_bytes(&[0; 16])
      .err()
      .unwrap();
    let error = BridgeError::from(error);
    assert_eq!(error.code, "save.bad-magic");
    assert_eq!(
      error.details,
      [
        ("magic", Detail::Number(0)),
        ("expected", Detail::Number(0x5356_4156)),
      ]
    );
  }

  #[test]
  fn modes_are_names_and_unsupported_mappers_name_the_mapper() {
    let error = BridgeError::from(SaveStateError::ModeMismatch {
      found: SystemMode::Cgb,
      expected: SystemMode::Dmg,
    });
    assert_eq!(error.code, "save.mode-mismatch");
    assert_eq!(
      error.details,
      [
        ("found", Detail::Text("cgb")),
        ("expected", Detail::Text("dmg")),
      ]
    );

    let error = BridgeError::from(MapperError::NotImplemented {
      mapper: MapperType::MBC6,
    });
    assert_eq!(error.code, "rom.unsupported-mapper");
    assert_eq!(error.details, [("mapper", Detail::Text("MBC6"))]);
  }
}
