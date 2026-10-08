//! Phase 5 small-register integration tests: the CGB infrared port (RP,
//! $FF56), the read-only PCM digital-output readback ($FF76/$FF77), and the
//! post-boot BGP/OBP palette defaults the boot ROM leaves behind.

use spelpojk::{Engine, EngineOptions, SystemMode};

/// 32 KiB zeroed ROM with the given CGB header flag and a valid checksum.
/// The CPU idles on a stream of NOPs from 0x0100 — harmless, and it keeps
/// the APU clocking so PCM readback can be observed.
fn rom(cgb_flag: u8) -> Vec<u8> {
  let mut rom = vec![0u8; 32 * 1024];
  rom[0x0143] = cgb_flag; // 0x80 = CGB+DMG, 0x00 = DMG-only
  rom[0x0147] = 0x00; // Mapper None
  rom[0x0148] = 0x00; // 2 banks (32 KiB)
  let mut checksum: u8 = 0;
  for &byte in &rom[0x0134..=0x014C] {
    checksum = checksum.wrapping_sub(byte).wrapping_sub(1);
  }
  rom[0x014D] = checksum;
  rom
}

fn engine(mode: SystemMode) -> Engine {
  let cgb_flag = if mode == SystemMode::Cgb { 0x80 } else { 0x00 };
  Engine::try_new_with_options(
    rom(cgb_flag),
    &EngineOptions {
      mode: Some(mode),
    },
  )
  .expect("valid ROM")
}

fn cgb() -> Engine {
  engine(SystemMode::Cgb)
}

fn dmg() -> Engine {
  engine(SystemMode::Dmg)
}

/// The boot ROM leaves BGP as the identity map ($FC) and both OBJ palettes
/// blank ($FF); the emulator primes those defaults for both modes.
#[test]
fn post_boot_palette_defaults() {
  for mode in [SystemMode::Dmg, SystemMode::Cgb] {
    let mut emu = engine(mode);
    assert_eq!(emu.read(0xFF47), 0xFC, "BGP identity");
    assert_eq!(emu.read(0xFF48), 0xFF, "OBP0 blank");
    assert_eq!(emu.read(0xFF49), 0xFF, "OBP1 blank");
  }
}

/// RP ($FF56) is CGB-only: bit 0 echoes the LED (emitting), bit 1 is the
/// receiver and reads high when idle. Unmapped ($FF) on DMG.
#[test]
fn ir_port_is_cgb_only_and_echoes() {
  let mut emu = cgb();
  emu.write(0xFF56, 0x01); // LED on
  let r = emu.read(0xFF56);
  assert_eq!(r & 0x01, 0x01, "bit 0 echoes emitting");
  assert_eq!(r & 0x02, 0x02, "bit 1 reads high (no signal)");
  emu.write(0xFF56, 0x00); // LED off
  assert_eq!(emu.read(0xFF56), 0x02, "LED off, receiver idle");

  let mut emu = dmg();
  assert_eq!(emu.read(0xFF56), 0xFF, "RP unmapped on DMG");
}

/// PCM ($FF76/$FF77) are CGB-only and read-only: silent ($00) with the APU
/// off, unmapped ($FF) on DMG, and writes do not stick.
#[test]
fn pcm_registers_are_cgb_read_only() {
  let mut emu = dmg();
  assert_eq!(emu.read(0xFF76), 0xFF, "PCM12 unmapped on DMG");
  assert_eq!(emu.read(0xFF77), 0xFF, "PCM34 unmapped on DMG");

  let mut emu = cgb();
  assert_eq!(emu.read(0xFF76), 0x00, "PCM12 silent with APU off");
  assert_eq!(emu.read(0xFF77), 0x00, "PCM34 silent with APU off");
  emu.write(0xFF76, 0xAA);
  assert_eq!(emu.read(0xFF76), 0x00, "PCM12 is read-only");
}

/// PCM12's high nibble tracks channel 2's DAC; the low nibble (channel 1,
/// left off) stays silent.
#[test]
fn pcm12_reflects_channel2_dac() {
  let mut emu = cgb();
  emu.write(0xFF26, 0x80); // APU on
  emu.write(0xFF16, 0x00); // ch2 duty 0, length 0
  emu.write(0xFF17, 0xF0); // ch2 DAC on, volume 15, no envelope
  emu.write(0xFF18, 0xFF); // ch2 period low (max frequency)
  emu.write(0xFF19, 0x87); // ch2 trigger, length disabled, period high

  let mut ch2_high_seen = false;
  for _ in 0..2000 {
    emu.tick_cycles(4);
    let pcm12 = emu.read(0xFF76);
    assert_eq!(pcm12 & 0x0F, 0x00, "ch1 is off: low nibble stays silent");
    if pcm12 & 0xF0 != 0 {
      ch2_high_seen = true;
    }
  }
  assert!(ch2_high_seen, "ch2 DAC should drive PCM12's high nibble");
}

/// PCM34's high nibble tracks channel 4's (noise) DAC; the low nibble
/// (channel 3, left off) stays silent.
#[test]
fn pcm34_reflects_channel4_dac() {
  let mut emu = cgb();
  emu.write(0xFF26, 0x80); // APU on
  emu.write(0xFF20, 0x00); // ch4 length 0
  emu.write(0xFF21, 0xF0); // ch4 DAC on, volume 15, no envelope
  emu.write(0xFF22, 0x00); // ch4 clock: fastest divisor
  emu.write(0xFF23, 0x80); // ch4 trigger, length disabled

  let mut ch4_high_seen = false;
  for _ in 0..2000 {
    emu.tick_cycles(4);
    let pcm34 = emu.read(0xFF77);
    assert_eq!(pcm34 & 0x0F, 0x00, "ch3 is off: low nibble stays silent");
    if pcm34 & 0xF0 != 0 {
      ch4_high_seen = true;
    }
  }
  assert!(ch4_high_seen, "ch4 DAC should drive PCM34's high nibble");
}
