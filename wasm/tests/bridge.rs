//! Bridge contract tests. They run in Node through `wasm-bindgen-test-runner`:
//! `npm test --workspace spelpojk-wasm`.
#![cfg(target_arch = "wasm32")]

use spelpojk_wasm::{Engine, inspect_rom};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_test::wasm_bindgen_test;

/// dmg-acid2: a valid ROM with no battery, so its saves are empty.
const ROM: &[u8] = include_bytes!("../../core/tests/roms/dmg-acid2.gb");
/// One frame of T-cycles.
const FRAME_CYCLES: u32 = 154 * 456;

/// The string property `key` of a thrown value.
fn text(error: &JsValue, key: &str) -> String {
  js_sys::Reflect::get(error, &key.into())
    .unwrap()
    .as_string()
    .unwrap()
}

#[wasm_bindgen_test]
fn rejects_bytes_that_are_not_a_rom() {
  assert!(Engine::new(&[0; 0x150]).is_err());
}

#[wasm_bindgen_test]
fn a_bad_rom_throws_an_engine_error_with_a_code_and_a_stack() {
  let error = JsValue::from(Engine::new(&[0; 0x150]).err().unwrap());
  assert!(error.is_instance_of::<js_sys::Error>());
  assert_eq!(text(&error, "name"), "EngineError");
  assert_eq!(text(&error, "code"), "rom.bad-checksum");
  assert_ne!(text(&error, "stack"), "");
}

#[wasm_bindgen_test]
fn details_are_plain_properties() {
  let error = JsValue::from(inspect_rom(&[0; 16]).err().unwrap());
  assert_eq!(text(&error, "code"), "rom.too-short");
  let details = js_sys::Reflect::get(&error, &"details".into()).unwrap();
  let size = js_sys::Reflect::get(&details, &"size".into()).unwrap();
  assert_eq!(size.as_f64(), Some(16.0));
}

/// A 32 KiB ROM whose header declares cartridge type `cart_type` and no RAM,
/// with a valid checksum.
fn rom_of_type(cart_type: u8) -> Vec<u8> {
  let mut rom = vec![0_u8; 0x8000];
  rom[0x0147] = cart_type;
  let mut checksum: u8 = 0;
  for &byte in &rom[0x0134..=0x014C] {
    checksum = checksum.wrapping_sub(byte).wrapping_sub(1);
  }
  rom[0x014D] = checksum;
  rom
}

#[wasm_bindgen_test]
fn a_name_in_details_arrives_as_a_string() {
  // A header that declares MBC6, which the core does not implement.
  let rom = rom_of_type(0x20);
  let error = JsValue::from(Engine::new(&rom).err().unwrap());
  assert_eq!(text(&error, "code"), "rom.unsupported-mapper");
  let details = js_sys::Reflect::get(&error, &"details".into()).unwrap();
  assert_eq!(text(&details, "mapper"), "MBC6");
}

#[wasm_bindgen_test]
fn a_bad_state_throws_a_save_code() {
  let mut engine = Engine::new(ROM).unwrap();
  let error = JsValue::from(engine.load_state(&[0; 16]).err().unwrap());
  assert_eq!(text(&error, "code"), "save.bad-magic");
}

#[wasm_bindgen_test]
fn a_frame_completes_and_copies_out() {
  let mut engine = Engine::new(ROM).unwrap();
  engine.tick_cycles(FRAME_CYCLES * 2);
  assert!(engine.frames_completed() >= 1);
  let mut pixels = vec![0_u16; 160 * 144];
  assert_eq!(engine.copy_completed_frame_bgr555(&mut pixels), 160 * 144);
}

#[wasm_bindgen_test]
fn a_short_buffer_gets_no_frame() {
  let mut engine = Engine::new(ROM).unwrap();
  engine.tick_cycles(FRAME_CYCLES * 2);
  assert_eq!(engine.copy_completed_frame_bgr555(&mut [0_u16; 10]), 0);
}

#[wasm_bindgen_test]
fn audio_is_drained_by_consume() {
  let mut engine = Engine::new(ROM).unwrap();
  engine.tick_cycles(FRAME_CYCLES);
  let available = engine.audio_frames_available();
  assert!(available > 0);
  let mut out = vec![0_i16; available * 2];
  assert_eq!(engine.copy_audio_stereo(&mut out), available);
  engine.consume_audio(available);
  assert_eq!(engine.audio_frames_available(), 0);
}

#[wasm_bindgen_test]
fn a_saved_state_restores_the_machine_exactly() {
  let mut engine = Engine::new(ROM).unwrap();
  engine.tick_cycles(FRAME_CYCLES * 3);
  let saved = engine.save_state().unwrap();
  engine.tick_cycles(FRAME_CYCLES * 2);
  engine.load_state(&saved).unwrap();
  assert_eq!(engine.save_state().unwrap(), saved);
}

#[wasm_bindgen_test]
fn bytes_that_are_not_a_state_are_refused() {
  let mut engine = Engine::new(ROM).unwrap();
  assert!(engine.load_state(&[0; 16]).is_err());
}

#[wasm_bindgen_test]
fn a_game_without_a_battery_saves_nothing() {
  let mut engine = Engine::new(ROM).unwrap();
  assert!(engine.save_battery().is_empty());
  engine.load_battery(&[1, 2, 3]);
  assert!(engine.save_battery().is_empty());
}

#[wasm_bindgen_test]
fn the_header_is_read_without_a_game() {
  let info = inspect_rom(ROM).unwrap();
  assert_eq!(info.title(), "DMG-ACID2");
  assert_eq!(info.color(), "dmg");
  assert_eq!(info.mapper(), "ROM");
  assert_eq!(info.rom_bytes() as usize, ROM.len());
  assert_eq!(info.ram_bytes(), 0);
  assert!(!info.battery());
  assert!(inspect_rom(&[0; 16]).is_err());
}

#[wasm_bindgen_test]
fn inspect_refuses_what_new_refuses() {
  let rom = rom_of_type(0x20);
  assert!(Engine::new(&rom).is_err());
  let error = JsValue::from(inspect_rom(&rom).err().unwrap());
  assert_eq!(text(&error, "code"), "rom.unsupported-mapper");
  let details = js_sys::Reflect::get(&error, &"details".into()).unwrap();
  assert_eq!(text(&details, "mapper"), "MBC6");
}

#[wasm_bindgen_test]
fn an_mbc2_reports_its_512_bytes_of_ram() {
  // The header declares no RAM for MBC2: its 512 cells sit on the chip.
  let info = inspect_rom(&rom_of_type(0x05)).unwrap();
  assert_eq!(info.mapper(), "MBC2");
  assert_eq!(info.ram_bytes(), 512);
}
