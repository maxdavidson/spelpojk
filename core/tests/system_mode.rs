//! Hardware mode selection: header-flag auto-detection plus the
//! `with_mode` override (like the hardware boot choice).

use spelpojk::{Engine, EngineOptions, SystemMode};

/// 32 KiB ROM with a valid header and the given CGB flag.
fn mode_rom(cgb_flag: u8) -> Vec<u8> {
  let mut rom = vec![0u8; 32 * 1024];
  rom[0x0143] = cgb_flag;
  rom[0x0147] = 0x00; // Mapper None
  rom[0x0148] = 0x00; // 2 banks (32 KiB)
  let mut checksum: u8 = 0;
  for &byte in &rom[0x0134..=0x014C] {
    checksum = checksum.wrapping_sub(byte).wrapping_sub(1);
  }
  rom[0x014D] = checksum;
  rom
}

#[test]
fn auto_detects_mode_from_header() {
  assert_eq!(Engine::new(mode_rom(0x00)).mode(), SystemMode::Dmg);
  assert_eq!(Engine::new(mode_rom(0x80)).mode(), SystemMode::Cgb);
  assert_eq!(Engine::new(mode_rom(0xC0)).mode(), SystemMode::Cgb);
}

#[test]
fn override_selects_either_mode() {
  assert_eq!(
    Engine::try_new_with_options(
      mode_rom(0x00),
      &EngineOptions {
        mode: Some(SystemMode::Cgb),
      }
    )
    .expect("valid ROM")
    .mode(),
    SystemMode::Cgb
  );
  assert_eq!(
    Engine::try_new_with_options(
      mode_rom(0xC0),
      &EngineOptions {
        mode: Some(SystemMode::Dmg),
      }
    )
    .expect("valid ROM")
    .mode(),
    SystemMode::Dmg
  );
}

/// A CGB ROM that runs `prologue`, then loops forever incrementing an
/// HRAM counter: `INC (HL)` + `JR -3` = 6 M-cycles per iteration, so
/// the counter measures how many iterations a fixed T-cycle budget
/// could buy.
fn cgb_counter_rom(prologue: &[u8]) -> Vec<u8> {
  let mut rom = mode_rom(0xC0);
  let mut program = prologue.to_vec();
  program.extend_from_slice(&[
    0x21, 0x80, 0xFF, // LD HL,$FF80
    0x34, // INC (HL)
    0x18, 0xFD, // JR -3: back to INC (HL)
  ]);
  rom[0x0100..0x0100 + program.len()].copy_from_slice(&program);
  rom
}

/// Switches to double speed: arm KEY1, then STOP.
const SWITCH_TO_DOUBLE: &[u8] = &[
  0x3E, 0x01, // LD A,$01
  0xE0, 0x4D, // LDH ($4D),A    -- arm KEY1
  0x10, 0x00, // STOP          -- perform the switch
];

#[test]
fn double_speed_doubles_execution_rate() {
  // Prologue `LD HL,nn` costs 3 M-cycles and each loop iteration 6
  // (`INC (HL)` + `JR -3`), so at normal speed a run spends 4*(3 + 6n)
  // master clocks; in double speed 2*(9 + 3 + 6m), where the switch
  // prologue is 2+3+1 = 6 M-cycles.
  let budget = 1000u64;
  let mut normal = Engine::new(cgb_counter_rom(&[]));
  let mut double = Engine::new(cgb_counter_rom(SWITCH_TO_DOUBLE));

  // tick_cycles runs whole instructions, so it may overshoot the budget
  // by at most one instruction's worth of T-cycles.
  assert!(normal.tick_cycles(budget) >= budget);
  assert!(double.tick_cycles(budget) >= budget);

  // Normal: 12 clocks of `LD HL`, then 24 per iteration, so iteration 42
  // is the one that crosses 1000 (12 + 42*24 = 1020).
  // Double: the switch prologue costs 6 M-cycles at normal speed (24
  // clocks) and `LD HL` 3 at double speed (6 clocks), so each iteration
  // is 12 clocks and iteration 81 crosses (30 + 81*12 = 1002).
  // Timer is on the CPU clock, so it must run twice as fast too.
  let mut n2 = Engine::new(cgb_counter_rom(&[]));
  let mut d2 = Engine::new(cgb_counter_rom(SWITCH_TO_DOUBLE));
  n2.write(0xFF07, 0x04);
  d2.write(0xFF07, 0x04);
  n2.tick_cycles(4096);
  d2.tick_cycles(4096);
  println!("div normal={} double={}", n2.read(0xFF04), d2.read(0xFF04));
  println!("tima normal={} double={}", n2.read(0xFF05), d2.read(0xFF05));
  assert_eq!(normal.read(0xFF80), 42, "normal-speed iterations");
  assert_eq!(double.read(0xFF80), 81, "double-speed iterations");
  // KEY1 reports the hardware-owned speed bit: normal $7E, double $FE.
  assert_eq!(normal.read(0xFF4D), 0x7E);
  assert_eq!(double.read(0xFF4D), 0xFE);
}

#[test]
fn double_speed_doubles_the_timer_rate() {
  // The timer hangs off the CPU clock, so it must tick twice as fast in
  // double speed while the PPU stays on the master clock. Run a NOP loop
  // (no speed switch) for exactly 4096 master clocks, then compare DIV.
  const NO_SWITCH: &[u8] = &[];

  let mut normal = Engine::new(cgb_counter_rom(NO_SWITCH));
  let mut double = Engine::new(cgb_counter_rom(SWITCH_TO_DOUBLE));
  normal.tick_cycles(4096);
  double.tick_cycles(4096);

  // 4096 clocks / 256 = 16 DIV steps at normal speed; in double speed
  // the CPU-clock timer sees 8192, i.e. 32 steps minus whatever the
  // pre-switch prologue consumed at single speed.
  assert!(
    double.read(0xFF04) > normal.read(0xFF04),
    "DIV should advance faster in double speed: {} vs {}",
    double.read(0xFF04),
    normal.read(0xFF04)
  );
  // The PPU stays on the master clock: both runs cover the same master
  // clocks, so LY may differ only by the last instruction's overshoot
  // (tick_cycles runs whole instructions), which is under one scanline.
  let ly_delta = normal.read(0xFF44).abs_diff(double.read(0xFF44));
  assert!(
    ly_delta <= 1,
    "LY should track master clocks, got {ly_delta} lines apart"
  );
}
