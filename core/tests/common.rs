//! Shared harness for running Blargg test ROMs.
//!
//! Test ROMs report via the serial port (SB/SC) and/or cartridge RAM at
//! $A000 (status) / $A004 (text, with a $DE,$B0,$61 signature at
//! $A001-$A003). The `cpu_instrs`/`instr_timing` ROMs print over serial;
//! the `dmg_sound` singles never touch serial and report via cart RAM
//! only. Both channels are merged before looking for the verdict.

/// Outcome of running a test ROM.
pub enum RomResult {
  /// The ROM reported PASS.
  Pass,
  /// The ROM reported a failure; carries the full output for diagnostics.
  Fail(String),
  /// The ROM did not finish within the cycle budget; carries partial output.
  Timeout(String),
}

/// Cycle ceiling shared by all Blargg ROM runs: `2_000 * 100_000` CPU cycles
/// (~19 s of simulated time). Healthy test ROMs finish in a small fraction of
/// this; the ceiling only bounds how long a broken run takes before it is
/// reported as a timeout.
pub const ROM_BUDGET_CHUNKS: u64 = 2_000;

/// Run a Blargg ROM and panic with a descriptive message on failure/timeout.
///
/// Shared by every Blargg suite through the `blargg_tests!` macros, but
/// each suite compiles this module separately — so a suite that only
/// uses `assert_rom_passes_in` (via `blargg_tests_in!`) would flag this
/// as dead. The allow keeps the shared helper warning-free everywhere.
///
/// # Panics
///
/// Panics when the ROM reports failure or exhausts the cycle budget.
#[allow(dead_code)]
pub fn assert_rom_passes(name: &str, rom: &'static [u8]) {
  assert_rom_passes_in(name, rom, None);
}

/// [`assert_rom_passes`] with the system mode forced. See
/// [`run_rom_in`] for why that matters here.
///
/// # Panics
///
/// Panics if the ROM reports a failure or does not finish within its budget.
pub fn assert_rom_passes_in(
  name: &str,
  rom: &'static [u8],
  mode: Option<spelpojk_core::SystemMode>,
) {
  match run_rom_in(rom, ROM_BUDGET_CHUNKS, mode) {
    RomResult::Pass => {}
    RomResult::Fail(output) => panic!("{name} failed:\n{output}"),
    RomResult::Timeout(output) => panic!("{name} timed out:\n{output}"),
  }
}

/// Declare one `#[test]` per ROM. Each entry becomes its own test function,
/// so `cargo test` runs them all in parallel (one thread per test).
/// ROMs are embedded at compile time, so tests are hermetic: no fixture
/// files need to exist at runtime.
#[macro_export]
macro_rules! blargg_tests {
  ($($name:ident : $path:expr),* $(,)?) => {
    $(
      #[test]
      fn $name() {
        static ROM: &[u8] =
          include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/", $path));
        common::assert_rom_passes(stringify!($name), ROM);
      }
    )*
  };
}

/// One test per ROM with the system mode forced. Same shape as
/// [`blargg_tests`]; used where the ROM's own header would boot it in
/// the wrong mode.
#[macro_export]
macro_rules! blargg_tests_in {
  ($mode:expr => $($name:ident : $path:expr),* $(,)?) => {
    $(
      #[test]
      fn $name() {
        static ROM: &[u8] =
          include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/", $path));
        common::assert_rom_passes_in(
          stringify!($name), ROM, Some($mode),
        );
      }
    )*
  };
}

/// Run a Blargg test ROM and classify its result.
///
/// `max_chunks` bounds the run at `max_chunks * 100_000` CPU cycles.
///
/// Serial-output ROMs (`cpu_instrs`, `instr_timing`, `mem_timing`) print
/// via SB/SC; the `dmg_sound` singles never touch serial and report via
/// cartridge RAM ($A000 status / $A004 text with a $DE,$B0,$61 signature).
/// Both channels are merged before looking for the verdict.
pub fn run_rom_in(
  rom: &'static [u8],
  max_chunks: u64,
  mode: Option<spelpojk_core::SystemMode>,
) -> RomResult {
  let built = match mode {
    Some(mode) => spelpojk_core::Engine::new_in_mode(rom, mode),
    None => spelpojk_core::Engine::new(rom),
  };
  let mut emu = match built {
    Ok(emu) => emu,
    Err(e) => return RomResult::Fail(format!("invalid ROM: {e}")),
  };

  let mut output: Vec<u8> = Vec::new();

  for _ in 0..max_chunks {
    emu.tick_cycles(100_000);
    output.extend_from_slice(&emu.take_serial());

    let mut text = String::from_utf8_lossy(&output).into_owned();
    if let Some(mem_text) = read_memory_result(&mut emu)
      && !mem_text.is_empty()
    {
      if !text.is_empty() {
        text.push('\n');
      }
      text.push_str(&mem_text);
    }
    if text.contains("Passed") {
      return RomResult::Pass;
    }
    if text.contains("Failed") {
      return RomResult::Fail(text.trim().to_string());
    }
  }

  let mut text = String::from_utf8_lossy(&output).into_owned();
  if let Some(mem_text) = read_memory_result(&mut emu)
    && !mem_text.is_empty()
  {
    if !text.is_empty() {
      text.push('\n');
    }
    text.push_str(&mem_text);
  }
  RomResult::Timeout(text.trim().to_string())
}

/// Read the Blargg result text from cartridge RAM ($A004).
///
/// Returns `None` if the signature at $A001-$A003 is not present (the test
/// has not written its result yet, or does not use the memory output).
pub fn read_memory_result(emu: &mut spelpojk_core::Engine) -> Option<String> {
  let sig: [u8; 3] = [emu.read(0xA001), emu.read(0xA002), emu.read(0xA003)];
  if sig != [0xDE, 0xB0, 0x61] {
    return None;
  }
  // Zero-terminated text at $A004. Long outputs (e.g. the wave tests
  // print 69 lines) need a generous cap; stay inside the 8 KiB cart RAM.
  let mut text = Vec::new();
  for i in 0..0x1C00u16 {
    let b = emu.read(0xA004 + i);
    if b == 0 {
      break;
    }
    text.push(b);
  }
  Some(String::from_utf8_lossy(&text).into_owned())
}
