use super::*;

// ---------------------------------------------------------------------------
// Save states
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct SaveState {
  /// Global header checksum of the ROM the state was taken from.
  rom: u16,
  cpu: CpuSaveState,
  ppu: PpuSaveState,
  timer: TimerSaveState,
  apu: ApuSaveState,
  serial: SerialSaveState,
  joypad: JoypadSaveState,
  memory: MemorySaveState,
  cartridge: CartridgeSaveState,
  mode: SystemMode,
}

// ---------------------------------------------------------------------------
// Serialization
// ---------------------------------------------------------------------------

/// Failure to encode or decode a save state.
#[derive(Error, Debug)]
pub enum SaveStateError {
  /// The buffer is shorter than the fixed envelope.
  #[error("save state too short: {len} bytes, need at least {needed}")]
  TooShort {
    /// Length of the buffer offered.
    len: usize,
    /// Bytes the envelope needs.
    needed: usize,
  },
  /// The envelope's magic is not ours.
  #[error("bad save state magic {magic:#010X}, expected {expected:#010X}")]
  BadMagic {
    /// Magic read from the buffer.
    magic: u32,
    /// The magic this build writes.
    expected: u32,
  },
  /// The state was written by an incompatible version of the format.
  #[error("unsupported save state version {found}, expected {expected}")]
  UnsupportedVersion {
    /// Version read from the buffer.
    found: u32,
    /// The version this build writes and reads.
    expected: u32,
  },
  /// The envelope's length field disagrees with the buffer's size. This is
  /// what catches a truncated or over-long blob before the decoder starts.
  #[error(
    "save state length mismatch: header declares {declared} bytes, buffer holds {len}"
  )]
  LengthMismatch {
    /// Body length the header declares.
    declared: usize,
    /// Body length actually present.
    len: usize,
  },
  /// The body did not decode.
  #[error("save state failed to decode: {0}")]
  Decode(#[from] postcard::Error),
  /// Bytes follow the decoded body. A well-formed state ends exactly where
  /// its length field says, so anything after it is corruption.
  #[error("save state has {extra} trailing bytes after the body")]
  TrailingBytes {
    /// Bytes past the end of the decoded state.
    extra: usize,
  },
  /// The state was taken from a cartridge with a different ROM image.
  #[error(
    "save state is for ROM {found:#06X}, this engine runs ROM {expected:#06X}"
  )]
  RomMismatch {
    /// ROM identity the state was taken from (global header checksum).
    found: u16,
    /// ROM identity of the engine being restored.
    expected: u16,
  },
  /// The state's cartridge mapper is not the one this cartridge uses.
  #[error("save state was taken with a different cartridge mapper")]
  MapperMismatch,
  /// The state was taken from an engine in a different hardware mode.
  #[error("save state is for {found:?} hardware, this engine is {expected:?}")]
  ModeMismatch {
    /// Mode the state was taken from.
    found: SystemMode,
    /// Mode of the engine being restored.
    expected: SystemMode,
  },
  /// A field decoded but holds a value this engine cannot restore safely.
  #[error(
    "save state field `{field}` holds a value this engine cannot restore"
  )]
  Invalid {
    /// Name of the offending field, for diagnostics.
    field: &'static str,
  },
  /// The body failed to encode.
  #[error("save state failed to encode: {0}")]
  Encode(postcard::Error),
  /// The encoded body is too long for the envelope's `u32` length field.
  #[error("save state body is {len} bytes, more than the envelope can record")]
  BodyTooLarge {
    /// Body length that did not fit.
    len: usize,
  },
}

/// Wire format: a fixed envelope, then a `postcard`-encoded [`SaveState`].
/// The envelope stays hand-rolled on purpose. Postcard's format is not
/// self-describing, so a state written by a different build of the core can
/// decode into garbage that only shows up as a crash much later; the magic,
/// the version, and the length each catch one class of that. The length in
/// particular lets a corrupt or truncated blob be rejected before the
/// decoder starts, rather than half-way through a struct.
const SAVE_STATE_MAGIC: u32 = 0x5356_4156; // "SAVE"
const SAVE_STATE_VERSION: u32 = 16;
/// magic (4) + version (4) + body length (4).
pub(super) const ENVELOPE_LEN: usize = 12;

impl SaveState {
  /// Encode this state into `out`, replacing whatever it held.
  ///
  /// Reusing the caller's `Vec`, rather than returning a fresh buffer, lets a
  /// frontend keep one allocation across saves — a save state is roughly half
  /// a megabyte, and the emulated frame rate makes per-save allocation
  /// measurable. The `postcard` body extends that `Vec` in place, so its
  /// capacity is reused and only grows when a state is larger than the
  /// previous one.
  ///
  /// # Errors
  ///
  /// Returns [`SaveStateError::Encode`] if the state cannot be encoded, and
  /// [`SaveStateError::BodyTooLarge`] if the body exceeds the envelope's
  /// 4 GiB length field. No Game Boy state comes near that. On error, `out`
  /// is left empty.
  pub fn save_into(&self, out: &mut Vec<u8>) -> Result<(), SaveStateError> {
    out.clear();
    out.reserve(ENVELOPE_LEN);
    out.extend_from_slice(&SAVE_STATE_MAGIC.to_le_bytes());
    out.extend_from_slice(&SAVE_STATE_VERSION.to_le_bytes());
    // Body length backfilled below; the placeholder reserves the field.
    let len_at = out.len();
    out.extend_from_slice(&0u32.to_le_bytes());

    let body = std::mem::take(out);
    let body =
      postcard::to_extend(self, body).map_err(SaveStateError::Encode)?;
    *out = body;
    // The body is everything the placeholder pushed past.
    let body_len = out.len() - (len_at + 4);
    let Ok(declared) = u32::try_from(body_len) else {
      out.clear();
      return Err(SaveStateError::BodyTooLarge { len: body_len });
    };
    out[len_at..len_at + 4].copy_from_slice(&declared.to_le_bytes());
    Ok(())
  }

  /// Decode a save state from `buf`, which must be a buffer written by
  /// [`SaveState::save_into`].
  ///
  /// Borrows the input: the only allocations are the snapshot's own owned
  /// fields (APU audio buffer, serial output, cartridge RAM).
  ///
  /// # Errors
  ///
  /// Returns a [`SaveStateError`] variant when the buffer is not one of
  /// ours, was written by an incompatible version, disagrees with its own
  /// length field, or does not decode.
  pub fn load_from_bytes(buf: &[u8]) -> Result<Self, SaveStateError> {
    if buf.len() < ENVELOPE_LEN {
      return Err(SaveStateError::TooShort {
        len: buf.len(),
        needed: ENVELOPE_LEN,
      });
    }
    let magic = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
    if magic != SAVE_STATE_MAGIC {
      return Err(SaveStateError::BadMagic {
        magic,
        expected: SAVE_STATE_MAGIC,
      });
    }
    let version = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]);
    if version != SAVE_STATE_VERSION {
      return Err(SaveStateError::UnsupportedVersion {
        found: version,
        expected: SAVE_STATE_VERSION,
      });
    }
    let declared =
      u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]) as usize;
    let len = buf.len() - ENVELOPE_LEN;
    if declared != len {
      return Err(SaveStateError::LengthMismatch { declared, len });
    }
    let (state, rest) =
      postcard::take_from_bytes::<Self>(&buf[ENVELOPE_LEN..])?;
    if !rest.is_empty() {
      return Err(SaveStateError::TrailingBytes { extra: rest.len() });
    }
    Ok(state)
  }
}

impl Engine {
  /// Snapshot the whole engine: every device that affects execution
  /// determinism, through its own `snapshot()` method.
  ///
  /// Each device owns its snapshot shape, so this stays a list of calls
  /// rather than a field-by-field copy, and adding a device to the engine
  /// means adding one line here plus a `snapshot` on that device.
  pub fn save_state(&self) -> SaveState {
    // The live mapper register state (ROM/RAM bank, RTC, ...), tagged by
    // which mapper implements it. Only the active one is Some, which is
    // what the restore below matches on.
    SaveState {
      rom: self.dev.cartridge.rom_identity(),
      cpu: self.cpu.snapshot(),
      ppu: self.ppu.snapshot(),
      timer: self.dev.timer.snapshot(),
      apu: self.dev.apu.snapshot(),
      serial: self.dev.serial.snapshot(),
      joypad: self.dev.joypad.snapshot(),
      memory: self.dev.mem.snapshot(),
      cartridge: self.dev.cartridge.snapshot(),
      mode: self.mode,
    }
  }

  /// Restore from a snapshot produced by [`Engine::save_state`].
  ///
  /// Takes the state by value: restoring consumes it, and the two owned
  /// buffers in it (the APU's pending audio and the serial output queue)
  /// move into the engine rather than being copied.
  ///
  /// # Errors
  ///
  /// Returns [`SaveStateError::ModeMismatch`] for a snapshot from another
  /// hardware mode, [`SaveStateError::RomMismatch`] for one from another ROM,
  /// [`SaveStateError::MapperMismatch`] for one from another cartridge mapper,
  /// and [`SaveStateError::Invalid`] for a field whose value or size this
  /// engine cannot restore. Every check runs before anything is applied, so
  /// an error leaves the engine exactly as it was.
  pub fn load_state(&mut self, state: SaveState) -> Result<(), SaveStateError> {
    if state.mode != self.mode {
      return Err(SaveStateError::ModeMismatch {
        found: state.mode,
        expected: self.mode,
      });
    }
    let expected = self.dev.cartridge.rom_identity();
    if state.rom != expected {
      return Err(SaveStateError::RomMismatch {
        found: state.rom,
        expected,
      });
    }
    self.ppu.check_snapshot(&state.ppu)?;
    self.dev.apu.check_snapshot(&state.apu)?;
    self.dev.mem.check_snapshot(&state.memory)?;
    self.dev.cartridge.check_snapshot(&state.cartridge)?;

    self.cpu.restore(&state.cpu);
    self.ppu.restore(&state.ppu);
    self.dev.timer.restore(&state.timer);
    self.dev.apu.restore(state.apu);
    self.dev.serial.restore(&state.serial);
    self.dev.joypad.restore(&state.joypad);
    self.dev.mem.restore(&state.memory);
    self.dev.cartridge.restore_snapshot(&state.cartridge);
    self.mode = state.mode;
    Ok(())
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::engine::tests::engine;

  fn snapshot() -> SaveState {
    let mut emu = engine();
    emu.tick_cycles(1_000);
    emu.save_state()
  }

  #[test]
  fn trailing_bytes_after_the_body_are_rejected() {
    let mut buf = Vec::new();
    snapshot().save_into(&mut buf).expect("encode");
    buf.push(0);
    // Keep the envelope honest so the length check passes and the decoder
    // is the one that sees the extra byte.
    let body_len = u32::try_from(buf.len() - ENVELOPE_LEN).expect("fits");
    buf[8..12].copy_from_slice(&body_len.to_le_bytes());
    assert!(matches!(
      SaveState::load_from_bytes(&buf),
      Err(SaveStateError::TrailingBytes { extra: 1 })
    ));
  }

  /// A 32 KiB ROM of the given cartridge type, with a valid header.
  fn rom_of_type(cartridge_type: u8) -> Vec<u8> {
    let mut rom = vec![0u8; 32 * 1024];
    rom[0x0147] = cartridge_type;
    crate::test_support::fix_header_checksum(&mut rom);
    rom
  }

  #[test]
  fn a_snapshot_from_another_mapper_is_refused() {
    let mut plain = Engine::new(rom_of_type(0x00)).expect("valid ROM");
    let mbc5 = Engine::new(rom_of_type(0x19)).expect("valid ROM");
    assert!(matches!(
      plain.load_state(mbc5.save_state()),
      Err(SaveStateError::MapperMismatch)
    ));
  }

  #[test]
  fn a_snapshot_from_another_rom_is_refused() {
    // The global checksum is not covered by the header checksum, so this
    // changes the ROM's identity and nothing else.
    let mut other_rom = rom_of_type(0x00);
    other_rom[0x014F] = 1;
    let mut other = Engine::new(other_rom).expect("valid ROM");
    let plain = Engine::new(rom_of_type(0x00)).expect("valid ROM");
    assert!(matches!(
      other.load_state(plain.save_state()),
      Err(SaveStateError::RomMismatch { .. })
    ));
  }

  #[test]
  fn an_mbc2_cartridge_round_trips_through_bytes() {
    let emu = Engine::new(rom_of_type(0x05)).expect("valid ROM");
    let mut buf = Vec::new();
    emu.save_state().save_into(&mut buf).expect("encode");
    let state = SaveState::load_from_bytes(&buf).expect("decode");
    let mut again = Engine::new(rom_of_type(0x05)).expect("valid ROM");
    again.load_state(state).expect("same mapper and ROM");
  }
}
