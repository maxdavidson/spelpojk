//! Mooneye acceptance tests.
//!
//! Mooneye reports its verdict through a "magic breakpoint" rather than
//! text: the test loads a result into B,C,D,E,H,L and executes `ld b,b`
//! (opcode $40) — a no-op real code never emits — then halts. The
//! signature is Fibonacci on pass (3, 5, 8, 13, 21, 34) and $42 in every
//! register on fail.
//!
//! The core does not act on the breakpoint; it counts them
//! (`Engine::debug_magic_breakpoints`) and the harness reads the
//! registers. That keeps the frontend's reporting convention out of the
//! emulator core.
//!
//! GPLv3+ (Joonas Javanainen) — see `tests/roms/mooneye/README.md`, which
//! flags that this is copyleft unlike the Blargg set.
//!
//! Current state: all 66 pass.

use spelpojk::{Engine, SystemMode};

/// Cycle ceiling per ROM: 400 x 100k. Mooneye tests are short; the
/// ceiling only bounds a broken run.
const CHUNKS: u64 = 400;

/// Verdict.
enum Outcome {
  Pass,
  Fail(String),
  Timeout,
}

fn run(rom: &'static [u8], mode: Option<SystemMode>) -> Outcome {
  let built = match mode {
    Some(mode) => Engine::try_new_in_mode(rom, mode),
    None => Engine::try_new(rom),
  };
  let mut emu = match built {
    Ok(emu) => emu,
    Err(e) => return Outcome::Fail(format!("invalid ROM: {e}")),
  };
  for _ in 0..CHUNKS {
    emu.tick_cycles(100_000);
    let _ = emu.take_serial();
    if emu.debug_magic_breakpoints() > 0 {
      let r = emu.cpu_regs();
      // Fibonacci: 3, 5, 8, 13, 21, 34.
      let sig = (r.b(), r.c(), r.d(), r.e(), r.h(), r.l());
      return if sig == (3, 5, 8, 13, 21, 34) {
        Outcome::Pass
      } else {
        Outcome::Fail(format!(
          "registers A={:02X} F={:02X} B={:02X} C={:02X} D={:02X} \
           E={:02X} H={:02X} L={:02X}",
          r.a(),
          r.f(),
          r.b(),
          r.c(),
          r.d(),
          r.e(),
          r.h(),
          r.l()
        ))
      };
    }
  }
  Outcome::Timeout
}

/// One test per ROM.
macro_rules! mooneye_tests {
  ($($name:ident : $path:expr),* $(,)?) => {
    $(
      #[test]
      fn $name() {
        static ROM: &[u8] =
          include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/", $path));
        match run(ROM, None) {
          Outcome::Pass => {}
          Outcome::Fail(d) => panic!("{} failed: {d}", stringify!($name)),
          Outcome::Timeout => {
            panic!("{} timed out after {CHUNKS} chunks", stringify!($name))
          }
        }
      }
    )*
  };
}

mooneye_tests! {
  tim00: "tests/roms/mooneye/acceptance/timer/tim00.gb",
  tim01: "tests/roms/mooneye/acceptance/timer/tim01.gb",
  tim10: "tests/roms/mooneye/acceptance/timer/tim10.gb",
  tim11: "tests/roms/mooneye/acceptance/timer/tim11.gb",
  tim00_div_trigger: "tests/roms/mooneye/acceptance/timer/tim00_div_trigger.gb",
  tim01_div_trigger: "tests/roms/mooneye/acceptance/timer/tim01_div_trigger.gb",
  tim10_div_trigger: "tests/roms/mooneye/acceptance/timer/tim10_div_trigger.gb",
  tim11_div_trigger: "tests/roms/mooneye/acceptance/timer/tim11_div_trigger.gb",
  div_write: "tests/roms/mooneye/acceptance/timer/div_write.gb",
  tima_reload: "tests/roms/mooneye/acceptance/timer/tima_reload.gb",
  tima_write_reloading: "tests/roms/mooneye/acceptance/timer/tima_write_reloading.gb",
  tma_write_reloading: "tests/roms/mooneye/acceptance/timer/tma_write_reloading.gb",
  rapid_toggle: "tests/roms/mooneye/acceptance/timer/rapid_toggle.gb",
  boot_div_dmg_abc_mgb: "tests/roms/mooneye/acceptance/boot_div-dmgABCmgb.gb",
  boot_hwio_dmg_abc_mgb: "tests/roms/mooneye/acceptance/boot_hwio-dmgABCmgb.gb",
  boot_regs_dmg_abc: "tests/roms/mooneye/acceptance/boot_regs-dmgABC.gb",
  ie_push: "tests/roms/mooneye/acceptance/interrupts/ie_push.gb",
  rapid_di_ei: "tests/roms/mooneye/acceptance/rapid_di_ei.gb",
  serial_boot_sclk_align: "tests/roms/mooneye/acceptance/serial/boot_sclk_align-dmgABCmgb.gb",
  bits_mem_oam: "tests/roms/mooneye/acceptance/bits/mem_oam.gb",
  bits_reg_f: "tests/roms/mooneye/acceptance/bits/reg_f.gb",
  bits_unused_hwio: "tests/roms/mooneye/acceptance/bits/unused_hwio-GS.gb",
  instr_daa: "tests/roms/mooneye/acceptance/instr/daa.gb",
  oam_dma_basic: "tests/roms/mooneye/acceptance/oam_dma/basic.gb",
  oam_dma_reg_read: "tests/roms/mooneye/acceptance/oam_dma/reg_read.gb",
  oam_dma_sources: "tests/roms/mooneye/acceptance/oam_dma/sources-GS.gb",
  oam_dma_restart: "tests/roms/mooneye/acceptance/oam_dma_restart.gb",
  oam_dma_start: "tests/roms/mooneye/acceptance/oam_dma_start.gb",
  oam_dma_timing: "tests/roms/mooneye/acceptance/oam_dma_timing.gb",
  add_sp_e_timing: "tests/roms/mooneye/acceptance/add_sp_e_timing.gb",
  call_cc_timing: "tests/roms/mooneye/acceptance/call_cc_timing.gb",
  call_cc_timing2: "tests/roms/mooneye/acceptance/call_cc_timing2.gb",
  call_timing: "tests/roms/mooneye/acceptance/call_timing.gb",
  call_timing2: "tests/roms/mooneye/acceptance/call_timing2.gb",
  di_timing: "tests/roms/mooneye/acceptance/di_timing-GS.gb",
  div_timing: "tests/roms/mooneye/acceptance/div_timing.gb",
  ei_sequence: "tests/roms/mooneye/acceptance/ei_sequence.gb",
  ei_timing: "tests/roms/mooneye/acceptance/ei_timing.gb",
  halt_ime0_ei: "tests/roms/mooneye/acceptance/halt_ime0_ei.gb",
  halt_ime0_nointr_timing: "tests/roms/mooneye/acceptance/halt_ime0_nointr_timing.gb",
  halt_ime1_timing: "tests/roms/mooneye/acceptance/halt_ime1_timing.gb",
  halt_ime1_timing2: "tests/roms/mooneye/acceptance/halt_ime1_timing2-GS.gb",
  if_ie_registers: "tests/roms/mooneye/acceptance/if_ie_registers.gb",
  intr_timing: "tests/roms/mooneye/acceptance/intr_timing.gb",
  jp_cc_timing: "tests/roms/mooneye/acceptance/jp_cc_timing.gb",
  jp_timing: "tests/roms/mooneye/acceptance/jp_timing.gb",
  ld_hl_sp_e_timing: "tests/roms/mooneye/acceptance/ld_hl_sp_e_timing.gb",
  pop_timing: "tests/roms/mooneye/acceptance/pop_timing.gb",
  push_timing: "tests/roms/mooneye/acceptance/push_timing.gb",
  ret_cc_timing: "tests/roms/mooneye/acceptance/ret_cc_timing.gb",
  ret_timing: "tests/roms/mooneye/acceptance/ret_timing.gb",
  reti_intr_timing: "tests/roms/mooneye/acceptance/reti_intr_timing.gb",
  reti_timing: "tests/roms/mooneye/acceptance/reti_timing.gb",
  rst_timing: "tests/roms/mooneye/acceptance/rst_timing.gb",
  ppu_intr_1_2_timing: "tests/roms/mooneye/acceptance/ppu/intr_1_2_timing-GS.gb",
  ppu_intr_2_0_timing: "tests/roms/mooneye/acceptance/ppu/intr_2_0_timing.gb",
  ppu_intr_2_mode0_timing: "tests/roms/mooneye/acceptance/ppu/intr_2_mode0_timing.gb",
  ppu_intr_2_mode0_timing_sprites: "tests/roms/mooneye/acceptance/ppu/intr_2_mode0_timing_sprites.gb",
  ppu_intr_2_mode3_timing: "tests/roms/mooneye/acceptance/ppu/intr_2_mode3_timing.gb",
  ppu_intr_2_oam_ok_timing: "tests/roms/mooneye/acceptance/ppu/intr_2_oam_ok_timing.gb",
  ppu_stat_irq_blocking: "tests/roms/mooneye/acceptance/ppu/stat_irq_blocking.gb",
  ppu_hblank_ly_scx_timing: "tests/roms/mooneye/acceptance/ppu/hblank_ly_scx_timing-GS.gb",
  ppu_lcdon_timing: "tests/roms/mooneye/acceptance/ppu/lcdon_timing-GS.gb",
  ppu_lcdon_write_timing: "tests/roms/mooneye/acceptance/ppu/lcdon_write_timing-GS.gb",
  ppu_stat_lyc_onoff: "tests/roms/mooneye/acceptance/ppu/stat_lyc_onoff.gb",
  ppu_vblank_stat_intr: "tests/roms/mooneye/acceptance/ppu/vblank_stat_intr-GS.gb",
}
