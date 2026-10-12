use super::*;

/// A ROM the header validator accepts: mapper None, 32 KiB, no battery,
/// header checksum fixed up. Same shape the opcode-flag tests use.
fn test_rom() -> Vec<u8> {
  let mut rom = vec![0u8; 32 * 1024];
  rom[0x0143] = 0xC0; // CGB required
  rom[0x0147] = 0x00; // Mapper None
  rom[0x0148] = 0x00; // 32 KiB
  rom[0x0149] = 0x00; // no cartridge RAM
  let mut checksum: u8 = 0;
  for &b in &rom[0x0134..=0x014C] {
    checksum = checksum.wrapping_sub(b).wrapping_sub(1);
  }
  rom[0x014D] = checksum;
  rom
}

pub(super) fn engine() -> Engine {
  Engine::new(test_rom())
}

/// With the LCD off no VBlank ever arrives, so `tick_to_vblank` must stop on
/// its budget: it runs the CPU for the whole budget, returns, and leaves the
/// frame counter where it was.
#[test]
fn tick_to_vblank_is_bounded_with_the_lcd_off() {
  let mut emu = engine();
  emu.write(0xFF40, 0x00); // LCDC: LCD off
  let before = emu.frames_completed();

  let budget = 10_000;
  let ran = emu.tick_to_vblank(budget);

  assert!(ran >= budget, "ran {ran}, expected at least {budget}");
  assert!(ran < budget + 1_000, "overshot the budget: ran {ran}");
  assert_eq!(emu.frames_completed(), before);
}

/// The round trip must reproduce the engine bit for bit, not merely
/// "close enough": a snapshot that loses state is how a restored game
/// diverges from the one it was taken from. Comparing the encoded bytes
/// checks every device at once without reaching into their fields.
#[test]
fn save_and_restore_round_trips() {
  let mut emu = engine();
  emu.tick_cycles(154 * 456 * 30);

  let mut buf = Vec::new();
  emu.save_state().save_into(&mut buf).expect("encode");
  let after = SaveState::load_from_bytes(&buf).expect("decode");

  let mut restored = engine();
  restored.load_state(after).expect("restore");
  let mut again = Vec::new();
  restored.save_state().save_into(&mut again).expect("encode");
  assert_eq!(buf, again);
}

/// `save_into` reuses the caller's allocation rather than growing a new
/// buffer per save: a second save must not reallocate.
#[test]
fn save_into_reuses_the_callers_capacity() {
  let mut emu = engine();
  emu.tick_cycles(154 * 456);

  let mut buf = Vec::new();
  emu.save_state().save_into(&mut buf).expect("encode");
  let len = buf.len();
  let ptr = buf.as_ptr();

  // Same-sized state into the same buffer: no reallocation, so the pointer
  // is unchanged. (A capacity check alone cannot fail, since capacity never
  // shrinks.)
  emu.save_state().save_into(&mut buf).expect("encode");
  assert_eq!(buf.len(), len);
  assert_eq!(buf.as_ptr(), ptr, "save_into reallocated the caller's buffer");
}

/// The envelope is what stops a buffer from some other source (or a
/// truncated file) being fed to the decoder.
#[test]
fn garbage_is_rejected() {
  assert!(matches!(
    SaveState::load_from_bytes(&[0u8; 4]),
    Err(SaveStateError::TooShort { .. })
  ));
  let mut buf = vec![0u8; 12];
  buf[0] = 0xFF; // right size, wrong magic
  assert!(matches!(
    SaveState::load_from_bytes(&buf),
    Err(SaveStateError::BadMagic { .. })
  ));
}

/// A version bump must be refused rather than silently mis-decoded.
#[test]
fn a_newer_version_is_refused() {
  let emu = engine();
  let mut buf = Vec::new();
  emu.save_state().save_into(&mut buf).expect("encode");
  // Version 1 is the only one this writes; anything else must be refused.
  buf[4] = 2;
  assert!(matches!(
    SaveState::load_from_bytes(&buf),
    Err(SaveStateError::UnsupportedVersion { .. })
  ));
}

/// The length field catches a truncated body before decoding starts.
#[test]
fn a_truncated_body_is_caught() {
  let emu = engine();
  let mut buf = Vec::new();
  emu.save_state().save_into(&mut buf).expect("encode");
  buf.truncate(buf.len() / 2);
  assert!(matches!(
    SaveState::load_from_bytes(&buf),
    Err(SaveStateError::LengthMismatch { .. })
  ));
}

/// Restoring a snapshot onto an engine in the other hardware mode must be
/// refused, not silently half-applied.
#[test]
fn the_hardware_mode_is_checked_on_restore() {
  let state = engine().save_state();

  let mut dmg_rom = test_rom();
  dmg_rom[0x0143] = 0x00; // DMG
  let mut checksum: u8 = 0;
  for &b in &dmg_rom[0x0134..=0x014C] {
    checksum = checksum.wrapping_sub(b).wrapping_sub(1);
  }
  dmg_rom[0x014D] = checksum;
  let mut dmg = Engine::new(dmg_rom);
  assert_eq!(dmg.mode(), SystemMode::Dmg);

  assert!(
    matches!(
      dmg.load_state(state),
      Err(SaveStateError::ModeMismatch {
        found: SystemMode::Cgb,
        expected: SystemMode::Dmg,
      })
    ),
    "a CGB snapshot must not restore onto DMG"
  );
}
