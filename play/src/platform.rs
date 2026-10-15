//! OS-backed wrappers for the core's platform abstractions: wall-clock
//! time and file persistence. The core defines the traits and the
//! byte-level APIs; this module provides the native implementations.

use std::path::{Path, PathBuf};

use spelpojk::{Engine, RealTimeClock};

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

/// Build a ready-to-run engine: host clock injected so MBC3 RTC
/// games keep real time, battery RAM restored when a save file exists.
///
/// # Panics
///
/// Panics when the ROM file cannot be read or has an invalid header.
pub fn boot(rom_path: &str) -> Engine {
  let rom = std::fs::read(rom_path).expect("failed to read ROM");
  let mut emu = Engine::try_new(rom).expect("invalid ROM header");
  emu.set_clock(Box::new(SystemClock));
  load_battery(&mut emu, rom_path);
  emu
}

/// Save-file path for a ROM: `<rom>.sav` next to the ROM.
pub fn sav_path(rom_path: &str) -> PathBuf {
  Path::new(rom_path).with_extension("sav")
}

/// Restore battery RAM from the save file. Missing file is a no-op.
///
/// # Panics
///
/// Panics on I/O errors other than a missing file (a corrupt save
/// dir is a setup problem worth surfacing).
pub fn load_battery(emu: &mut Engine, rom_path: &str) {
  let path = sav_path(rom_path);
  match std::fs::read(&path) {
    Ok(data) => emu.load_battery_bytes(&data),
    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
    Err(e) => panic!("failed to load battery RAM: {e}"),
  }
}

/// Persist battery RAM to the save file. Warns instead of failing:
/// losing a save on quit must never crash the frontend.
pub fn save_battery(emu: &Engine, rom_path: &str) {
  let bytes = emu.save_battery_bytes();
  if bytes.is_empty() {
    return;
  }
  if let Err(e) = std::fs::write(sav_path(rom_path), &bytes) {
    eprintln!("warning: failed to save battery RAM: {e}");
  }
}
