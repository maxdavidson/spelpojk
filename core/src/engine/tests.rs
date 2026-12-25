use super::*;
use crate::test_support::fix_header_checksum;

/// A ROM the header validator accepts: mapper None, 32 KiB, no battery,
/// header checksum fixed up. Same shape the opcode-flag tests use.
fn test_rom() -> Vec<u8> {
  let mut rom = vec![0u8; 32 * 1024];
  rom[0x0143] = 0xC0; // CGB required
  rom[0x0147] = 0x00; // Mapper None
  rom[0x0148] = 0x00; // 32 KiB
  rom[0x0149] = 0x00; // no cartridge RAM
  fix_header_checksum(&mut rom);
  rom
}

pub(super) fn engine() -> Engine {
  Engine::new(test_rom()).expect("valid ROM")
}

/// With the LCD off no `VBlank` ever arrives, so `tick_to_vblank` must stop on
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
  assert_eq!(
    buf.as_ptr(),
    ptr,
    "save_into reallocated the caller's buffer"
  );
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
  // Only the current version is written; the one after it must be refused.
  buf[4] += 1;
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
  fix_header_checksum(&mut dmg_rom);
  let mut dmg = Engine::new(dmg_rom).expect("valid ROM");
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

/// The test ROM with `program` at $0150, and an entry point that jumps there.
fn engine_running(program: &[u8]) -> Engine {
  let mut rom = test_rom();
  rom[0x0100..0x0103].copy_from_slice(&[0xC3, 0x50, 0x01]); // JP $0150
  rom[0x0150..0x0150 + program.len()].copy_from_slice(program);
  Engine::new(rom).expect("valid ROM")
}

/// A VRAM DMA holds the CPU for longer than the instruction that started it,
/// and a save state has no field for the rest of that stall. So no tick may
/// return with some of it left, or the restored CPU would run on early.
#[test]
fn a_save_right_after_a_vram_dma_resumes_identically() {
  // Start a 128-block GDMA, then count in B.
  let program = [
    0xAF, // XOR A
    0xE0, 0x51, 0xE0, 0x52, 0xE0, 0x53, 0xE0, 0x54, // source, destination
    0x06, 0x00, // LD B,0
    0x3E, 0x7F, 0xE0, 0x55, // LD A,$7F ; LDH ($55),A
    0x04, 0x18, 0xFD, // INC B ; JR -3
  ];
  let ticks: [fn(&mut Engine); 3] = [
    |emu| {
      emu.tick_cycles(1);
    },
    |emu| {
      emu.tick_to_vblank(1);
    },
    |emu| {
      emu.trace_instructions(1);
    },
  ];
  for tick in ticks {
    let mut emu = engine_running(&program);
    while emu.cpu_regs().pc() != 0x015F {
      tick(&mut emu);
    }
    let mut restored = engine_running(&program);
    restored.load_state(emu.save_state()).expect("restore");

    emu.tick_cycles(4_000);
    restored.tick_cycles(4_000);
    let (mut a, mut b) = (Vec::new(), Vec::new());
    emu.save_state().save_into(&mut a).expect("encode");
    restored.save_state().save_into(&mut b).expect("encode");
    assert!(a == b, "the engines diverged after the restore");
  }
}

/// A corrupt state is refused or runs, but never panics. The bytes changed
/// are the CPU's and the PPU's (with mode 3 under way), which come before the
/// framebuffers.
#[test]
fn a_corrupt_state_never_panics() {
  let mut emu = engine();
  emu.tick_cycles(456 * 10 + 130);
  let mut buf = Vec::new();
  emu.save_state().save_into(&mut buf).expect("encode");

  let mut target = engine();
  let mut refused = 0;
  for at in save::ENVELOPE_LEN..save::ENVELOPE_LEN + 210 {
    for value in [0x01, 0x0A, 0x7F] {
      let old = std::mem::replace(&mut buf[at], value);
      let loaded = SaveState::load_from_bytes(&buf)
        .and_then(|state| target.load_state(state));
      match loaded {
        Ok(()) => {
          target.tick_cycles(1_000);
        }
        Err(_) => refused += 1,
      }
      buf[at] = old;
    }
  }
  assert!(refused > 0, "no change was refused");
}

/// The DMG STAT write bug lasts a moment, and raises nothing with the LCD
/// off (`SameBoy` `GB_STAT_update`), so it must not wait for the LCD to turn on.
#[test]
fn a_stat_write_with_the_lcd_off_raises_nothing_when_it_turns_on() {
  let mut emu =
    Engine::new_in_mode(test_rom(), SystemMode::Dmg).expect("valid ROM");
  emu.write(0xFF40, 0x00); // LCD off
  emu.tick_cycles(100);
  emu.write(0xFF41, 0x00); // STAT: no source enabled
  emu.tick_cycles(100);
  emu.write(0xFF0F, 0x00);
  emu.write(0xFF40, 0x80); // LCD on, with LY = LYC = 0
  emu.tick_cycles(100);
  assert_eq!(emu.read(0xFF0F) & 0x02, 0, "a STAT interrupt was requested");
}
