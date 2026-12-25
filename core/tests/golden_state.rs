//! Pins the exact save-state bytes, audio and cycle counts of a few runs.
//! The other suites check that the emulation is right; this one checks that a
//! refactor changed nothing at all, the save-state layout included.
//!
//! An accuracy change moves these hashes on purpose: update them then. If the
//! layout moved, `SAVE_STATE_VERSION` has to go up too.
mod support;

use spelpojk_core::{Engine, SystemMode};

/// A CGB program: switch to double speed, copy with GDMA, then loop over an
/// `HBlank` DMA, an OAM DMA, a STAT read and a scroll.
const DMA_PROGRAM: &[u8] = &[
  0x3E, 0x01, 0xE0, 0x4D, 0x10, 0x00, // KEY1 = 1 ; STOP
  0x3E, 0x93, 0xE0, 0x40, // LCDC: LCD, tiles, objects and background on
  0x21, 0x00, 0xC0, // LD HL,$C000
  0x7D, 0x22, 0x7D, 0xB7, 0x20, 0xFA, // fill $C000-$C0FF with L
  0x3E, 0x01, 0xE0, 0x51, 0xAF, 0xE0, 0x52, // source $0100
  0x3E, 0x80, 0xE0, 0x53, 0xAF, 0xE0, 0x54, // destination $8000
  0x3E, 0x10, 0xE0, 0x55, // GDMA, 17 blocks
  // The loop, at $0175:
  0x3E, 0x01, 0xE0, 0x51, 0xAF, 0xE0, 0x52, // source $0100
  0x3E, 0x88, 0xE0, 0x53, 0xAF, 0xE0, 0x54, // destination $8800
  0x3E, 0x83, 0xE0, 0x55, // HBlank DMA, 4 blocks
  0x3E, 0xC0, 0xE0, 0x46, // OAM DMA from $C000
  0x06, 0x00, 0x05, 0x20, 0xFD, // LD B,0 ; DEC B ; JR NZ,-3
  0xF0, 0x41, 0xEA, 0x00, 0xC1, // STAT to $C100
  0x0C, 0x79, 0xE0, 0x43, // INC C ; SCX = C
  0xC3, 0x75, 0x01, // JP $0175
];

fn dma_rom() -> Vec<u8> {
  let mut rom = vec![0u8; 32 * 1024];
  rom[0x0100..0x0103].copy_from_slice(&[0xC3, 0x50, 0x01]); // JP $0150
  rom[0x0143] = 0xC0; // CGB only
  rom[0x0150..0x0150 + DMA_PROGRAM.len()].copy_from_slice(DMA_PROGRAM);
  support::fix_header_checksum(&mut rom);
  rom
}

/// FNV-1a, 64-bit.
fn hash(hash: &mut u64, bytes: &[u8]) {
  for &byte in bytes {
    *hash = (*hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3);
  }
}

/// Run `emu` to a few uneven checkpoints, and hash the state, the audio and
/// the cycles run at each.
fn run(emu: &mut Engine) -> u64 {
  let mut h = 0xCBF2_9CE4_8422_2325;
  let mut state = Vec::new();
  for budget in [1, 5_003, 70_224, 123_457, 1_000_003, 2_500_009] {
    let ran = emu.tick_cycles(budget) + emu.tick_to_vblank(80_000);
    let ran = ran + emu.tick_cycles(budget % 997);
    hash(&mut h, &ran.to_le_bytes());
    emu.save_state().save_into(&mut state).expect("encode");
    hash(&mut h, &state);
    for sample in emu.take_audio() {
      hash(&mut h, &sample.to_le_bytes());
    }
  }
  h
}

fn rom(name: &str) -> Vec<u8> {
  let path = format!("{}/tests/roms/{name}", env!("CARGO_MANIFEST_DIR"));
  std::fs::read(path).expect("test ROM")
}

/// The DMA program has to do what its hash is there to cover.
#[test]
fn the_dma_program_reaches_its_loop() {
  let mut emu = Engine::new_in_mode(dma_rom(), SystemMode::Cgb).expect("ROM");
  emu.tick_cycles(300_000);
  assert_eq!(emu.read(0xFF4D) & 0x80, 0x80, "double speed");
  assert_eq!(emu.read(0x8000), 0xC3, "GDMA");
  assert_eq!(emu.read(0x8800), 0xC3, "HBlank DMA");
  assert_eq!(emu.read(0xFE05), 0x05, "OAM DMA");
  assert_ne!(emu.read(0xFF43), 0, "the loop repeats");
}

#[test]
fn runs_are_bit_identical() {
  use SystemMode::{Cgb, Dmg};
  let runs = [
    ("dma", dma_rom(), Cgb, 0x6672_0227_82BA_F893),
    ("dmg-acid2", rom("dmg-acid2.gb"), Dmg, 0xADAC_F520_CE78_BE9D),
    (
      "cgb-acid2",
      rom("cgb-acid2.gbc"),
      Cgb,
      0x3447_0AF7_1C11_6ACD,
    ),
    (
      "cpu_instrs",
      rom("blargg/cpu_instrs_individual/01-special.gb"),
      Dmg,
      0x49B9_C592_FA8E_E204,
    ),
    (
      "dmg_sound",
      rom("blargg/dmg_sound_singles/01-registers.gb"),
      Dmg,
      0xA474_4709_1862_4890,
    ),
    (
      "oam_bug",
      rom("blargg/oam_bug_singles/8-instr_effect.gb"),
      Dmg,
      0x9C36_BC56_0B7A_A487,
    ),
  ];
  let mut changed = Vec::new();
  for (name, rom, mode, expected) in runs {
    let mut emu = Engine::new_in_mode(rom, mode).expect("valid ROM");
    let found = run(&mut emu);
    if found != expected {
      changed.push(format!("{name}: {found:#018x}"));
    }
  }
  assert!(changed.is_empty(), "changed runs: {changed:#?}");
}
