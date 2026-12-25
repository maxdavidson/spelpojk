//! OS-backed wrappers for the core's platform abstractions: wall-clock
//! time and file persistence. The core defines the traits and the
//! byte-level APIs; this module provides the native implementations.

use std::path::{Path, PathBuf};

use spelpojk_core::{Engine, EngineError, RealTimeClock};

/// Wall clock from the OS. Not available on wasm32 (no OS clock there),
/// which is exactly why it lives here and not in the core.
pub struct SystemClock;

impl RealTimeClock for SystemClock {
  fn current_seconds(&self) -> u32 {
    std::time::SystemTime::now()
      .duration_since(std::time::UNIX_EPOCH)
      .map_or(0, |d| u32::try_from(d.as_secs()).unwrap_or(u32::MAX))
  }
}

/// A file the frontend could not read, or a ROM the core rejects.
#[derive(Debug, thiserror::Error)]
pub enum PlatformError {
  /// A file could not be read. A missing save file is not an error.
  #[error("failed to read {}: {source}", path.display())]
  Read {
    /// The file that failed.
    path: PathBuf,
    /// The underlying I/O error.
    #[source]
    source: std::io::Error,
  },
  /// The ROM is not a bootable Game Boy image.
  #[error(transparent)]
  Engine(#[from] EngineError),
}

/// Build a ready-to-run engine: host clock injected so MBC3 RTC
/// games keep real time, battery RAM restored when a save file exists.
///
/// # Errors
///
/// Returns [`PlatformError::Read`] when the ROM file cannot be read or the
/// save file cannot be, and [`PlatformError::Engine`] when the ROM has an
/// invalid header.
pub fn boot(rom_path: &str) -> Result<Engine, PlatformError> {
  let rom = std::fs::read(rom_path).map_err(|source| PlatformError::Read {
    path: PathBuf::from(rom_path),
    source,
  })?;
  let mut emu = Engine::new(rom)?;
  emu.set_clock(Box::new(SystemClock));
  load_battery(&mut emu, rom_path)?;
  Ok(emu)
}

/// Save-file path for a ROM: `<rom>.sav` next to the ROM.
pub fn sav_path(rom_path: &str) -> PathBuf {
  Path::new(rom_path).with_extension("sav")
}

/// Restore battery RAM from the save file. Missing file is a no-op.
///
/// # Errors
///
/// Returns [`PlatformError::Read`] for I/O errors other than a missing file
/// (a corrupt save dir is a setup problem worth surfacing).
pub fn load_battery(
  emu: &mut Engine,
  rom_path: &str,
) -> Result<(), PlatformError> {
  let path = sav_path(rom_path);
  match std::fs::read(&path) {
    Ok(data) => emu.load_battery_bytes(&data),
    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
    Err(source) => return Err(PlatformError::Read { path, source }),
  }
  Ok(())
}

/// Write through a temp file and a rename, so a crash or a full disk leaves the
/// previous save intact.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
  let mut tmp = path.as_os_str().to_owned();
  tmp.push(".tmp");
  std::fs::write(&tmp, bytes)?;
  std::fs::rename(&tmp, path)
}

/// Persist battery RAM to the save file. Warns instead of failing:
/// losing a save on quit must never crash the frontend.
pub fn save_battery(emu: &Engine, rom_path: &str) {
  let bytes = emu.save_battery_bytes();
  if bytes.is_empty() {
    return;
  }
  if let Err(e) = write_atomic(&sav_path(rom_path), &bytes) {
    eprintln!("warning: failed to save battery RAM: {e}");
  }
}
