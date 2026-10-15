//! Bridge contract tests. They run in Node through `wasm-bindgen-test-runner`:
//! `npm test --workspace spelpojk-wasm`.
#![cfg(target_arch = "wasm32")]

use spelpojk_wasm::Engine;
use wasm_bindgen_test::wasm_bindgen_test;

/// dmg-acid2: a valid ROM with no battery, so its saves are empty.
const ROM: &[u8] = include_bytes!("../../core/tests/roms/dmg-acid2.gb");
/// One frame of T-cycles.
const FRAME_CYCLES: u32 = 154 * 456;

#[wasm_bindgen_test]
fn rejects_bytes_that_are_not_a_rom() {
  assert!(Engine::new(&[0; 0x150]).is_err());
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
fn a_game_without_a_battery_saves_nothing() {
  let mut engine = Engine::new(ROM).unwrap();
  assert!(engine.save_battery().is_empty());
  engine.load_battery(&[1, 2, 3]);
  assert!(engine.save_battery().is_empty());
}
