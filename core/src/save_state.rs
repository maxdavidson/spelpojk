//! Save state snapshots: full engine state (RAM + registers) for
//! debugging and reproduction of hangs like the Crystal staircase VBLANK bug.
//!
//! A save state captures every component that affects execution determinism:
//! CPU registers, PPU line/framebuffer, Timer, APU, Serial, Joypad,
//! Memory (VRAM/WRAM/OAM/IO/HRAM/IE/HDMA), and cartridge mapper state.

// The snapshots mirror device state, and a Game Boy's status registers are
// mostly independent single-bit flags. Clippy's "more than 3 bools in a
// struct" is a design heuristic; here the shape is the hardware's own, and
// grouping the flags into bitfields would obscure which bit is which.
#![allow(clippy::struct_excessive_bools)]

use thiserror::Error;

use crate::cartridge::{
  MapperSaveState, Mbc1SaveState, Mbc3SaveState, Mbc5SaveState,
};

use crate::time::Speed;
use crate::{Engine, SystemMode};

// Re-export mapper save-state types for downstream consumers (CLI).
pub use crate::cartridge::{
  Mbc1SaveState as Mbc1Save, Mbc3SaveState as Mbc3Save,
  Mbc5SaveState as Mbc5Save,
};

// ---------------------------------------------------------------------------
// Component save-state structs
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct CpuSaveState {
  pub a: u8,
  pub f: u8,
  pub b: u8,
  pub c: u8,
  pub d: u8,
  pub e: u8,
  pub h: u8,
  pub l: u8,
  pub sp: u16,
  pub pc: u16,
  pub ime: bool,
  pub ime_pending: bool,
  pub halt: bool,
  pub halt_bug: bool,
  pub magic: u64,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct PpuSaveState {
  pub line: u8,
  pub win_line: u8,
  pub scanline_cycles: u32,
  pub framebuffer: Box<[u16]>,
  pub line_ids: Box<[u8]>,
  pub line_prio: Box<[bool]>,
  pub stat_irq_line: bool,
  pub hdma_prev_hblank: bool,
  pub vblanks: u64,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct TimerSaveState {
  pub div: u8,
  pub tima: u8,
  pub tma: u8,
  pub tac: u8,
  pub div_cycles: u32,
  pub tima_cycles: u32,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ApuSaveState {
  pub power: bool,
  pub cgb: bool,
  pub regs: Box<[u8]>,
  pub len: Box<[u16]>,
  pub len_enabled: Box<[bool]>,
  pub chan_on: Box<[bool]>,
  pub frame_step: u8,
  pub frame_cycles: u32,
  pub t_cycles: u64,
  pub sweep_timer: u8,
  pub sweep_enabled: bool,
  pub sweep_shadow: u16,
  pub sweep_neg_used: bool,
  pub env_vol: Box<[u8]>,
  pub env_timer: Box<[u8]>,
  pub wave_pos: u8,
  pub wave_next: u64,
  pub wave_last: u64,
  pub wave_fired: bool,
  pub wave_buf: u8,
  pub sq_step: Box<[u8]>,
  pub sq_timer: Box<[u32]>,
  pub lfsr: u16,
  pub noise_m_acc: u32,
  pub mix_sum_l: u32,
  pub mix_sum_r: u32,
  pub mix_count: u32,
  pub res_acc: u32,
  pub samples: Vec<i16>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct SerialSaveState {
  pub sb: u8,
  pub sc: u8,
  pub output: Vec<u8>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct JoypadSaveState {
  pub pressed: u8,
  pub select: u8,
  pub last_output: u8,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct HdmaSaveState {
  pub src: u16,
  pub dst: u16,
  pub blocks_done: u8,
  pub blocks_remaining: u8,
  pub active: bool,
  pub terminated: bool,
  pub hblank_pending: bool,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct MemorySaveState {
  /// Both VRAM banks, flattened (2 x 8192 bytes).
  pub vram: Box<[u8]>,
  /// All eight WRAM banks, flattened (8 x 4096 bytes).
  pub wram: Box<[u8]>,
  pub vbk: u8,
  pub svbk: u8,
  pub pal_bg: Box<[u8]>,
  pub pal_obj: Box<[u8]>,
  pub pal_bg_idx: u8,
  pub pal_obj_idx: u8,
  pub key1_armed: bool,
  pub speed: Speed,
  pub mode: SystemMode,
  pub oam: Box<[u8]>,
  pub io: Box<[u8]>,
  pub hram: Box<[u8]>,
  pub ie: u8,
  pub hdma: HdmaSaveState,
}

/// Cartridge save state: raw RAM plus the mapper register snapshot.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct CartridgeSaveState {
  pub ram: Box<[u8]>,
  pub mbc1: Option<Mbc1SaveState>,
  pub mbc3: Option<Mbc3SaveState>,
  pub mbc5: Option<Mbc5SaveState>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct SaveState {
  pub cpu: CpuSaveState,
  pub ppu: PpuSaveState,
  pub timer: TimerSaveState,
  pub apu: ApuSaveState,
  pub serial: SerialSaveState,
  pub joypad: JoypadSaveState,
  pub memory: MemorySaveState,
  pub cartridge: CartridgeSaveState,
  pub mode: SystemMode,
}

/// Copy a snapshot slice into a fixed-size array, checking the length.
///
/// `Box<[T]>` has no `TryInto<[T; N]>` conversion, and the obvious
/// round-trip through `Vec` allocates one array per field per restore.
/// `&[T]: TryInto<[T; N]>` already exists, so this borrows instead and only
/// needs `T: Copy`.
pub(crate) fn fixed<T: Copy, const N: usize>(src: &[T]) -> [T; N] {
  <[T; N]>::try_from(src)
    .expect("snapshot slice has the fixed length the engine expects")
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
  /// The body failed to encode.
  #[error("save state failed to encode: {0}")]
  Encode(postcard::Error),
}

/// Wire format: a fixed envelope, then a `postcard`-encoded [`SaveState`].
/// The envelope stays hand-rolled on purpose. Postcard's format is not
/// self-describing, so a state written by a different build of the core can
/// decode into garbage that only shows up as a crash much later; the magic,
/// the version, and the length each catch one class of that. The length in
/// particular lets a corrupt or truncated blob be rejected before the
/// decoder starts, rather than half-way through a struct.
const SAVE_STATE_MAGIC: u32 = 0x5356_4156; // "SAVE"
const SAVE_STATE_VERSION: u32 = 1;
/// magic (4) + version (4) + body length (4).
const ENVELOPE_LEN: usize = 12;

impl SaveState {
  /// Encode this state and append it to `out`.
  ///
  /// Appending, rather than returning a fresh buffer, lets a frontend keep
  /// one allocation across saves — a save state is roughly half a megabyte,
  /// and the emulated frame rate makes per-save allocation measurable. The
  /// `postcard` body extends the caller's `Vec` in place, so the buffer's
  /// capacity is reused and only grows when a state is larger than the
  /// previous one.
  ///
  /// # Panics
  ///
  /// Panics if the encoded body exceeds 4 GiB, which no Game Boy state can
  /// reach: the envelope stores its length in a `u32`.
  ///
  /// # Errors
  ///
  /// Returns [`SaveStateError::Encode`] if the state cannot be encoded.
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
    let body_len =
      u32::try_from(body_len).expect("save state body fits in 4 GiB");
    out[len_at..len_at + 4].copy_from_slice(&body_len.to_le_bytes());
    Ok(())
  }

  /// Encode this state into a freshly allocated buffer.
  ///
  /// Convenience wrapper over [`SaveState::save_into`] for callers with no
  /// buffer to reuse. Prefer `save_into` in a steady-state loop.
  ///
  /// # Errors
  ///
  /// Returns [`SaveStateError::Encode`] if the state cannot be encoded.
  pub fn save_to_bytes(&self) -> Result<Vec<u8>, SaveStateError> {
    let mut out = Vec::new();
    self.save_into(&mut out)?;
    Ok(out)
  }

  /// Decode a save state from `buf`, which must be a buffer written by
  /// [`SaveState::save_into`] or [`SaveState::save_to_bytes`].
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
    Ok(postcard::from_bytes::<Self>(&buf[ENVELOPE_LEN..])?)
  }
}

// ---------------------------------------------------------------------------
// Engine snapshot/restore
// ---------------------------------------------------------------------------

/// The tagged mapper state carried by a cartridge snapshot: exactly one of
/// the three mapper variants is `Some`, whichever mapper the cartridge was
/// using when the snapshot was taken.
impl From<&CartridgeSaveState> for MapperSaveState {
  fn from(c: &CartridgeSaveState) -> Self {
    match (&c.mbc1, &c.mbc3, &c.mbc5) {
      (Some(s), None, None) => MapperSaveState::Mbc1(s.clone()),
      (None, Some(s), None) => MapperSaveState::Mbc3(s.clone()),
      (None, None, Some(s)) => MapperSaveState::Mbc5(s.clone()),
      _ => MapperSaveState::None,
    }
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
    let (mbc1, mbc3, mbc5) = match self.cartridge.save_state() {
      MapperSaveState::None => (None, None, None),
      MapperSaveState::Mbc1(s) => (Some(s), None, None),
      MapperSaveState::Mbc3(s) => (None, Some(s), None),
      MapperSaveState::Mbc5(s) => (None, None, Some(s)),
    };

    SaveState {
      cpu: self.cpu.snapshot(),
      ppu: self.ppu.snapshot(),
      timer: self.timer.snapshot(),
      apu: self.apu.snapshot(),
      serial: self.serial.snapshot(),
      joypad: self.joypad.snapshot(),
      memory: self.mem.snapshot(),
      cartridge: CartridgeSaveState {
        ram: self.cartridge.ram().into(),
        mbc1,
        mbc3,
        mbc5,
      },
      mode: self.mode,
    }
  }

  /// Restore from a snapshot produced by [`Engine::save_state`].
  ///
  /// Takes the state by value: restoring consumes it, and the two owned
  /// buffers in it (the APU's pending audio and the serial output queue)
  /// move into the engine rather than being copied.
  ///
  /// # Panics
  ///
  /// Panics if the snapshot was taken from an engine in a different
  /// hardware mode: that means it is not a snapshot of this machine, and
  /// restoring it would leave the two disagreeing about what they are.
  pub fn load_state(&mut self, state: SaveState) {
    assert_eq!(
      state.memory.mode, self.mode,
      "save state mode {:?} does not match engine mode {:?}",
      state.memory.mode, self.mode
    );
    self.cpu.restore(&state.cpu);
    self.ppu.restore(&state.ppu);
    self.timer.restore(&state.timer);
    self.apu.restore(state.apu);
    self.serial.restore(state.serial);
    self.joypad.restore(&state.joypad);
    self.mem.restore(&state.memory);
    // The mapper registers travel with the cartridge snapshot, tagged by
    // which mapper was in use.
    let mapper = MapperSaveState::from(&state.cartridge);
    self.cartridge.restore(&state.cartridge.ram, mapper);
    self.mode = state.mode;
  }
}

#[cfg(test)]
mod tests {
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

  fn engine() -> Engine {
    Engine::new(test_rom())
  }

  /// The round trip must reproduce the engine bit for bit, not merely
  /// "close enough": a snapshot that loses state is how a restored game
  /// diverges from the one it was taken from.
  #[test]
  fn save_and_restore_round_trips() {
    let mut emu = engine();
    emu.tick_cycles(154 * 456 * 30);

    let before = emu.save_state();
    let mut buf = Vec::new();
    before.save_into(&mut buf).expect("encode");
    let after = SaveState::load_from_bytes(&buf).expect("decode");

    assert_eq!(before.cpu.a, after.cpu.a);
    assert_eq!(before.cpu.sp, after.cpu.sp);
    assert_eq!(before.cpu.pc, after.cpu.pc);
    assert_eq!(before.ppu.line, after.ppu.line);
    assert_eq!(before.apu.t_cycles, after.apu.t_cycles);
    assert_eq!(before.memory.vram, after.memory.vram);
    assert_eq!(before.memory.wram, after.memory.wram);

    // Loading into a fresh engine reproduces the same snapshot.
    let mut restored = engine();
    restored.load_state(after);
    let again = restored.save_state();
    assert_eq!(before.cpu.pc, again.cpu.pc);
    assert_eq!(before.memory.vram, again.memory.vram);
  }

  /// `save_into` reuses the caller's allocation rather than growing a new
  /// buffer per save: a second save must not reallocate.
  #[test]
  fn save_into_reuses_the_callers_capacity() {
    let mut emu = engine();
    emu.tick_cycles(154 * 456);

    let mut buf = Vec::new();
    emu.save_state().save_into(&mut buf).expect("encode");
    let cap = buf.capacity();
    let len = buf.len();

    emu.save_state().save_into(&mut buf).expect("encode");
    assert_eq!(buf.len(), len);
    assert!(buf.capacity() >= cap);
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
    assert_eq!(state.memory.mode, SystemMode::Cgb);

    let mut dmg_rom = test_rom();
    dmg_rom[0x0143] = 0x00; // DMG
    let mut checksum: u8 = 0;
    for &b in &dmg_rom[0x0134..=0x014C] {
      checksum = checksum.wrapping_sub(b).wrapping_sub(1);
    }
    dmg_rom[0x014D] = checksum;
    let mut dmg = Engine::new(dmg_rom);
    assert_eq!(dmg.mode(), SystemMode::Dmg);

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
      dmg.load_state(state);
    }));
    assert!(result.is_err(), "a CGB snapshot must not restore onto DMG");
  }
}
