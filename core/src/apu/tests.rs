use super::*;
use crate::bus::Bus;
use crate::cartridge::Cartridge;
use crate::engine::SaveStateError;
use crate::joypad::Joypad;
use crate::memory::Memory;
use crate::ppu::PPU;
use crate::serial::Serial;
use crate::test_support::fix_header_checksum;
use crate::time::Speed;
use crate::timer::Timer;

fn test_cartridge() -> Cartridge {
  let mut rom = vec![0u8; 64 * 1024];
  rom[0x0147] = 0x00;
  rom[0x0148] = 0x01;
  rom[0x0149] = 0x00;
  fix_header_checksum(&mut rom);
  let static_rom: &'static [u8] = Box::leak(rom.into_boxed_slice());
  Cartridge::new(static_rom).expect("valid test ROM")
}

/// Owned devices for a bus-level test.
struct Harness {
  cartridge: Cartridge,
  apu: APU,
  timer: Timer,
  serial: Serial,
  joypad: Joypad,
  mem: Memory,
}

fn harness() -> Harness {
  Harness {
    cartridge: test_cartridge(),
    apu: APU::new(SystemMode::Dmg),
    timer: Timer::new_in_mode(SystemMode::Dmg),
    serial: Serial::new_in_mode(crate::SystemMode::Dmg),
    joypad: Joypad::new(),
    mem: Memory::new(),
  }
}

fn cgb_harness() -> Harness {
  Harness {
    cartridge: test_cartridge(),
    apu: APU::new(SystemMode::Cgb),
    timer: Timer::new_in_mode(SystemMode::Cgb),
    serial: Serial::new_in_mode(SystemMode::Cgb),
    joypad: Joypad::new(),
    mem: Memory::new_in_mode(SystemMode::Cgb),
  }
}

/// Ticks the APU as the bus does at normal speed: the DIV-APU input is bit 12
/// of a counter these ticks advance, so the sequencer steps every 8192
/// T-cycles. Each call advances the counter by `cycles`, so use chunk sizes
/// that do not skip a falling edge.
#[derive(Default)]
struct DivClock(u32);

impl DivClock {
  fn tick(&mut self, apu: &mut APU, cycles: u32) {
    self.0 += cycles;
    apu.tick(TCycles(cycles), self.0 & (1 << 12) != 0);
  }
}

impl Harness {
  fn bus(&mut self) -> Bus<'_> {
    Bus::new(
      &mut self.joypad,
      &mut self.apu,
      &mut self.timer,
      &mut self.serial,
      &mut self.cartridge,
      &mut self.mem,
    )
  }
}

/// Power on with full master volume and all channels on both sides.
fn power(bus: &mut Bus) {
  bus.write(0xFF26, 0x80);
  bus.write(0xFF24, 0x77);
  bus.write(0xFF25, 0xFF);
}

/// Trigger CH2 (no sweep) at ~440 Hz, volume 15, constant envelope,
/// length off. Returns the mixed samples for one second.
/// Ticks in 4096-T chunks (about 1 ms each); synthesis steps per T-cycle
/// inside each chunk.
fn square_440(bus: &mut Bus) -> Vec<i16> {
  bus.write(0xFF16, 0x80); // 50% duty
  bus.write(0xFF17, 0xF0); // vol 15, constant
  bus.write(0xFF18, 0xD6); // freq lo (1750 = 0x6D6)
  bus.write(0xFF19, 0x86); // trigger, freq hi
  let mut clock = DivClock::default();
  for _ in 0..1024 {
    clock.tick(bus.apu(), 4096);
  }
  bus.apu().take_samples()
}

/// The output follows the clock the host runs at: a host that runs the core
/// 0.46% fast (a 60 fps game on a 59.73 Hz part) still gets 44.1 kHz per second.
#[test]
fn output_rate_follows_the_clock_the_host_runs_at() {
  let mut apu = APU::new(SystemMode::Dmg);
  apu.write(0xFF26, 0x80); // power on; the DAC emits silence even with no channel
  apu.set_clock_hz(4_213_440);
  // One second at that clock: 1028 chunks of 4096 and one of 2752 T-cycles.
  let mut clock = DivClock::default();
  for _ in 0..1028 {
    clock.tick(&mut apu, 4096);
  }
  clock.tick(&mut apu, 2752);
  let frames = apu.take_samples().len() / 2;
  assert!((44_098..=44_102).contains(&frames), "frames: {frames}");
}

#[test]
fn output_rate_follows_the_device_rate_the_host_sets() {
  let mut apu = APU::new(SystemMode::Dmg);
  apu.write(0xFF26, 0x80); // power on; the DAC emits silence even with no channel
  apu.set_rate_hz(48_000);
  apu.set_clock_hz(4_194_304);
  // One second at the hardware clock: 1024 chunks of 4096 T-cycles.
  let mut clock = DivClock::default();
  for _ in 0..1024 {
    clock.tick(&mut apu, 4096);
  }
  let frames = apu.take_samples().len() / 2;
  assert!((47_999..=48_001).contains(&frames), "frames: {frames}");
}

/// Tick ~0.1 s in 4096-T chunks.
fn tick_tenth(bus: &mut Bus) {
  let mut clock = DivClock::default();
  for _ in 0..103 {
    clock.tick(bus.apu(), 4096);
  }
}

/// Register-file index math is const-evaluable.
#[test]
fn reg_index_is_const() {
  const NR13: usize = APU::idx(0xFF13);
  assert_eq!(NR13, 0x03);
}

/// Mirrors Blargg `dmg_sound` test 2 (`01-registers`): every APU
/// register loops through all 256 values and must read back the
/// written value `ORed` with its fixed mask.
#[test]
fn apu_register_readback_masks() {
  let mut cartridge = test_cartridge();
  let mut apu = APU::new(SystemMode::Dmg);
  let mut timer = Timer::new_in_mode(SystemMode::Dmg);
  let mut serial = Serial::new_in_mode(crate::SystemMode::Dmg);
  let mut joypad = Joypad::new();
  let mut mem = Memory::new();
  let mut bus = Bus::new(
    &mut joypad,
    &mut apu,
    &mut timer,
    &mut serial,
    &mut cartridge,
    &mut mem,
  );
  // shell init: sound off then on
  bus.write(0xFF26, 0);
  bus.write(0xFF26, 0x80);
  let mut clock = DivClock::default();
  let masks: [u8; 48] = [
    0x80, 0x3F, 0x00, 0xFF, 0xBF, 0xFF, 0x3F, 0x00, 0xFF, 0xBF, 0x7F, 0xFF,
    0x9F, 0xFF, 0xBF, 0xFF, 0xFF, 0x00, 0x00, 0xBF, 0x00, 0x00, 0x70, 0xFF,
    0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
  ];
  for d in 0..=u8::MAX {
    for (i, l) in (0x10u16..0x40).enumerate() {
      let addr = 0xFF00 + l;
      if l == 0x26 {
        // skip NR52 write/compare, but still mute + disable wave
        bus.write(0xFF25, 0);
        bus.write(0xFF1A, 0);
        continue;
      }
      bus.write(addr, d);
      let got = bus.read(addr);
      let want = d | masks[i];
      assert_eq!(
        got, want,
        "d={d:#04X} reg ${addr:04X}: got {got:#04X}, want {want:#04X}"
      );
      bus.write(0xFF25, 0);
      bus.write(0xFF1A, 0);
      // advance time a little like the ROM would
      clock.tick(bus.apu(), 48);
    }
  }
}

#[test]
fn square_frequency_440hz() {
  let mut h = harness();
  let mut bus = h.bus();
  power(&mut bus);
  let samples = square_440(&mut bus);
  // Stereo L,R interleaved: one second is 2 x 44_100 i16.
  assert_eq!(samples.len(), 2 * 44_100);
  // NR51 routes to both sides identically, so analyze the left channel.
  let left: Vec<i16> = samples.iter().step_by(2).copied().collect();
  let n = i64::try_from(left.len()).expect("sample count fits");
  let mean = left.iter().map(|s| i64::from(*s)).sum::<i64>() / n;
  // Count mean crossings: 440 Hz square => ~880/second.
  let mut crossings = 0u32;
  let mut above = i64::from(left[0]) > mean;
  for s in left.iter().skip(1) {
    let now = i64::from(*s) > mean;
    if now != above {
      crossings += 1;
      above = now;
    }
  }
  assert!(
    (860..=900).contains(&crossings),
    "expected ~880 crossings, got {crossings}"
  );
}

#[test]
fn stereo_panning_keeps_sides_discrete() {
  let mut h = harness();
  let mut bus = h.bus();
  power(&mut bus);
  bus.write(0xFF25, 0x20); // CH2 to left only (bit 5)
  bus.write(0xFF16, 0x80); // 50% duty
  bus.write(0xFF17, 0xF0); // vol 15, constant
  bus.write(0xFF18, 0xD6);
  bus.write(0xFF19, 0x86); // trigger, length off
  let mut clock = DivClock::default();
  for _ in 0..16 {
    clock.tick(bus.apu(), 4096);
  }
  let s = bus.apu().take_samples();
  assert!(!s.is_empty() && s.len().is_multiple_of(2));
  let left: Vec<i16> = s.iter().step_by(2).copied().collect();
  let right: Vec<i16> = s.iter().skip(1).step_by(2).copied().collect();
  assert!(right.iter().all(|v| *v == 0), "right side must be silent");
  assert!(left.iter().any(|v| *v != 0), "left side must carry signal");
}

#[test]
fn audio_buffer_consume_roundtrip() {
  let mut h = harness();
  let mut bus = h.bus();
  power(&mut bus);
  bus.write(0xFF16, 0x80);
  bus.write(0xFF17, 0xF0);
  bus.write(0xFF18, 0xD6);
  bus.write(0xFF19, 0x86); // trigger, both sides (NR51=$FF)
  let mut clock = DivClock::default();
  for _ in 0..16 {
    clock.tick(bus.apu(), 4096);
  }
  let frames = bus.apu().audio_buffer().len() / 2;
  assert!(frames > 0, "must have buffered frames");
  // Borrowed view matches an owned drain of the same prefix.
  let head: Vec<i16> = bus.apu().audio_buffer()[..4].to_vec();
  bus.apu().consume_samples(2);
  assert_eq!(bus.apu().audio_buffer().len() / 2, frames - 2);
  let rest = bus.apu().take_samples();
  assert_eq!(&rest[..2], &head[2..]);
  // Over-consume saturates instead of panicking.
  bus.apu().consume_samples(usize::MAX);
  assert_eq!(bus.apu().audio_buffer(), []);
}

#[test]
fn audio_pending_is_bounded_when_stalled() {
  let mut h = harness();
  let mut bus = h.bus();
  power(&mut bus);
  bus.apu().samples = vec![0x1234; MAX_PENDING_SAMPLES + 100];
  DivClock::default().tick(bus.apu(), 95); // a few mixer steps enforce the cap
  let n = bus.apu().audio_buffer().len();
  assert!(
    n <= MAX_PENDING_SAMPLES && n.is_multiple_of(2),
    "capped and frame-aligned, got {n}"
  );
  // The trim goes to half the cap in one move, so a stalled consumer does
  // not pay a whole-buffer memmove per sample. A few pushes may follow it.
  assert!(
    n <= MAX_PENDING_SAMPLES / 2 + 2,
    "trim should drop to half the cap, got {n}"
  );
}

#[test]
fn envelope_decay_shrinks_output() {
  let mut h = harness();
  let mut bus = h.bus();
  power(&mut bus);
  bus.write(0xFF16, 0x80); // 50% duty
  bus.write(0xFF17, 0xF1); // vol 15, decrease, period 1 (1/64 s/step)
  bus.write(0xFF18, 0xD6);
  bus.write(0xFF19, 0x86); // trigger, length off
  let mut clock = DivClock::default();
  for _ in 0..154 {
    clock.tick(bus.apu(), 4096); // ~0.15 s in chunks
  }
  let samples = bus.apu().take_samples();
  let first_max = samples[..1000].iter().map(|s| s.abs()).max().unwrap();
  let last_max = samples[samples.len() - 1000..]
    .iter()
    .map(|s| s.abs())
    .max()
    .unwrap();
  assert!(first_max > 0, "signal must exist before decay");
  assert!(
    last_max < first_max,
    "envelope must shrink output ({last_max} < {first_max})"
  );
}

#[test]
fn noise_lfsr_is_deterministic() {
  fn burst() -> Vec<i16> {
    let mut h = harness();
    let mut bus = h.bus();
    power(&mut bus);
    bus.write(0xFF20, 0x00); // length off
    bus.write(0xFF21, 0xF0); // vol 15, constant
    bus.write(0xFF22, 0x00); // fastest clock
    bus.write(0xFF23, 0x80); // trigger
    tick_tenth(&mut bus);
    bus.apu().take_samples()
  }
  let a = burst();
  let b = burst();
  assert_eq!(a, b, "same trigger must replay the same LFSR sequence");
  let peak = a.iter().map(|s| s.abs()).max().unwrap();
  assert!(peak > 0, "noise output must vary");
}

#[test]
fn wave_channel_plays_ram_ramp() {
  let mut h = harness();
  let mut bus = h.bus();
  power(&mut bus);
  // Ascending nibble pairs across wave RAM (0,0,1,1,...,15,15).
  for i in 0..16u8 {
    bus.write(0xFF30 + u16::from(i), (i << 4) | i);
  }
  bus.write(0xFF1A, 0x80); // DAC on
  bus.write(0xFF1B, 0x00); // length off
  bus.write(0xFF1C, 0x20); // volume full
  bus.write(0xFF1D, 0x6B); // freq lo (1899 = 0x76B, ~440 Hz ramp)
  bus.write(0xFF1E, 0x87); // trigger, freq hi
  tick_tenth(&mut bus);
  let samples = bus.apu().take_samples();
  let min = *samples.iter().min().unwrap();
  let max = *samples.iter().max().unwrap();
  assert!(
    max - min > 2000,
    "ramp must swing the output (got {min}..{max})"
  );
}

/// Hosts pace emulation off the sample count, so a game that turns the APU off
/// must not cost any samples.
#[test]
fn power_off_keeps_the_samples_already_mixed() {
  let samples = |power_off: bool| {
    let mut apu = APU::new(SystemMode::Dmg);
    apu.write(0xFF26, 0x80);
    apu.tick(TCycles(1_000), false);
    if power_off {
      apu.write(0xFF26, 0x00);
    }
    apu.tick(TCycles(1_000), false);
    apu.take_samples().len()
  };
  assert_eq!(samples(true), samples(false));
}

#[test]
fn silence_when_unpowered_or_idle() {
  let mut h = harness();
  let mut bus = h.bus();
  let mut clock = DivClock::default();
  clock.tick(bus.apu(), 1000);
  // Unpowered still emits samples: the DAC runs at 44.1 kHz whatever
  // the power flag, and hosts pace emulation off that rate. It just
  // carries silence rather than signal.
  let s = bus.apu().take_samples();
  // 1000 T-cycles at 4194304 Hz / 44100 Hz = ~10 stereo frames.
  assert_eq!(s.len(), 20, "still emitting while unpowered");
  assert!(s.iter().all(|v| *v == 0), "unpowered is silent");
  power(&mut bus);
  clock.tick(bus.apu(), 10_000);
  assert!(bus.apu().take_samples().iter().all(|s| *s == 0));
}

#[test]
fn check_snapshot_accepts_own_state_and_rejects_out_of_range_steps() {
  let apu = APU::new(SystemMode::Dmg);
  assert!(apu.check_snapshot(&apu.snapshot()).is_ok());

  let mut bad = apu.snapshot();
  bad.sq_step = vec![9, 0].into_boxed_slice();
  assert!(matches!(
    apu.check_snapshot(&bad),
    Err(SaveStateError::Invalid {
      field: "apu.sq_step"
    })
  ));

  let mut bad = apu.snapshot();
  bad.wave_pos = 32;
  assert!(matches!(
    apu.check_snapshot(&bad),
    Err(SaveStateError::Invalid {
      field: "apu.wave_pos"
    })
  ));

  let mut bad = apu.snapshot();
  bad.frame_step = 8;
  assert!(matches!(
    apu.check_snapshot(&bad),
    Err(SaveStateError::Invalid {
      field: "apu.frame_step"
    })
  ));
}

fn xorshift(state: &mut u64) -> u64 {
  *state ^= *state << 13;
  *state ^= *state >> 7;
  *state ^= *state << 17;
  *state
}

/// The span-batched synthesis must match the one-T-cycle reference exactly:
/// same timers, LFSR, resampler phase and samples, for random channel setups
/// and both short (instruction-sized) and long spans.
#[test]
fn batched_synthesis_matches_per_cycle_reference() {
  let mut seed = 0x2545_F491_4F6C_DD1D_u64;
  let byte = |seed: &mut u64| xorshift(seed).to_le_bytes()[0];
  for _ in 0..300 {
    let writes: [(u16, u8); 19] = [
      (0xFF26, 0x80),
      (0xFF24, byte(&mut seed)),
      (0xFF25, byte(&mut seed)),
      (0xFF10, byte(&mut seed) & 0x7F),
      (0xFF11, byte(&mut seed)),
      (0xFF12, byte(&mut seed) | 0x08),
      (0xFF13, byte(&mut seed)),
      (0xFF14, 0x80 | (byte(&mut seed) & 0x07)),
      (0xFF16, byte(&mut seed)),
      (0xFF17, byte(&mut seed) | 0x08),
      (0xFF18, byte(&mut seed)),
      (0xFF19, 0x80 | (byte(&mut seed) & 0x07)),
      (0xFF1A, 0x80),
      (0xFF1C, byte(&mut seed) & 0x60),
      (0xFF1D, byte(&mut seed)),
      (0xFF1E, 0x80 | (byte(&mut seed) & 0x07)),
      (0xFF21, byte(&mut seed) | 0x08),
      (0xFF22, byte(&mut seed)),
      (0xFF23, 0x80),
    ];
    let mut batched = APU::new(SystemMode::Dmg);
    let mut reference = APU::new(SystemMode::Dmg);
    for &(addr, value) in &writes {
      batched.write(addr, value);
      reference.write(addr, value);
    }
    for _ in 0..40 {
      let long = byte(&mut seed) % 4 == 0;
      let span = if long {
        u32::from(byte(&mut seed)) * 20
      } else {
        u32::from(byte(&mut seed) % 24) + 1
      };
      batched.run_synth(span);
      reference.run_synth_per_cycle(span);
      assert_eq!(batched.sq_timer, reference.sq_timer);
      assert_eq!(batched.sq_step, reference.sq_step);
      assert_eq!(batched.noise_m_acc, reference.noise_m_acc);
      assert_eq!(batched.lfsr, reference.lfsr);
      assert_eq!(batched.res_acc, reference.res_acc);
      assert_eq!(
        (batched.mix_sum_l, batched.mix_sum_r, batched.mix_count),
        (
          reference.mix_sum_l,
          reference.mix_sum_r,
          reference.mix_count
        ),
      );
      assert_eq!(batched.samples, reference.samples);
    }
  }
}

/// Ticking is lazy for the oscillators; the CGB PCM readback, computed from
/// the pending T-cycles, must equal what a catch-up would give.
#[test]
fn pcm_with_pending_cycles_matches_caught_up_state() {
  let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
  for _ in 0..200 {
    let mut apu = APU::new(SystemMode::Cgb);
    apu.write(0xFF26, 0x80);
    for addr in [
      0xFF12, 0xFF17, 0xFF21, 0xFF13, 0xFF18, 0xFF22, 0xFF11, 0xFF16,
    ] {
      apu.write(addr, xorshift(&mut seed).to_le_bytes()[0] | 0x08);
    }
    for addr in [0xFF14, 0xFF19, 0xFF23] {
      apu.write(addr, 0x80 | (xorshift(&mut seed).to_le_bytes()[0] & 0x07));
    }
    let mut clock = DivClock::default();
    for _ in 0..20 {
      for _ in 0..(xorshift(&mut seed) % 40) {
        clock.tick(&mut apu, 4);
      }
      let lazy = [apu.pcm(0xFF76), apu.pcm(0xFF77)];
      let mut caught_up = apu.clone();
      caught_up.flush_synth();
      assert_eq!(lazy, [caught_up.pcm(0xFF76), caught_up.pcm(0xFF77)]);
    }
  }
}

#[test]
fn audio_off_makes_no_samples_and_on_again_does() {
  let mut apu = APU::new(SystemMode::Dmg);
  apu.write(0xFF26, 0x80); // power on
  apu.set_clock_hz(4_194_304);
  apu.set_rate_hz(48_000);
  apu.set_audio_enabled(false);
  let mut clock = DivClock::default();
  for _ in 0..1000 {
    clock.tick(&mut apu, 70);
  }
  assert!(
    apu.take_samples().is_empty(),
    "no samples while audio is off"
  );
  apu.set_audio_enabled(true);
  for _ in 0..1000 {
    clock.tick(&mut apu, 70);
  }
  assert!(
    !apu.take_samples().is_empty(),
    "samples again once audio is on"
  );
}

/// Runs the bus until the timer counter reaches `until`. The counter starts
/// on a whole-M-cycle grid, so it lands on `until` exactly.
fn run_until_counter(h: &mut Harness, ppu: &mut PPU, until: u16) {
  while h.timer.counter() < until {
    h.bus().tick_devices(ppu);
  }
}

/// The frame sequencer follows DIV, so a DIV write that clears a set DIV-APU
/// bit is a falling edge: the next M-cycle steps the sequencer. The same
/// M-cycle without the write does not step it.
#[test]
fn div_write_that_clears_a_set_bit_steps_the_sequencer() {
  let mut h = harness();
  let mut ppu = PPU::new();
  // DIV bit 4 (counter bit 12) stays set for 4096 counts once it is set.
  while h.timer.counter() & (1 << 12) == 0 {
    h.bus().tick_devices(&mut ppu);
  }
  let before = h.apu.frame_step;
  h.bus().tick_devices(&mut ppu);
  assert_eq!(h.apu.frame_step, before, "no edge while the bit stays set");
  h.bus().write(0xFF04, 0);
  h.bus().tick_devices(&mut ppu);
  assert_eq!(
    h.apu.frame_step,
    (before + 1) & 7,
    "the DIV write is an edge"
  );
}

/// At double speed the sequencer follows DIV bit 5 (counter bit 13). The
/// falling edge of bit 4, at counter $2000, does not step it; the falling
/// edge of bit 5, at $4000, does.
#[test]
fn double_speed_steps_the_sequencer_on_div_bit_5() {
  let mut h = cgb_harness();
  h.mem.write(0xFF4D, 0x01); // arm the speed switch
  assert_eq!(h.mem.perform_speed_switch(), Speed::Double);
  let mut ppu = PPU::new();
  // The CGB counter starts at zero and moves 4 per double-speed M-cycle.
  run_until_counter(&mut h, &mut ppu, 0x1000);
  let before = h.apu.frame_step;
  run_until_counter(&mut h, &mut ppu, 0x2000);
  assert_eq!(
    h.apu.frame_step, before,
    "bit 4 is not the clock at double speed"
  );
  run_until_counter(&mut h, &mut ppu, 0x4000);
  assert_eq!(h.apu.frame_step, (before + 1) & 7, "bit 5 steps it");
}

/// The DIV level is part of the snapshot: a restored APU sees the same
/// falling edge the original would on its next tick.
#[test]
fn restored_apu_keeps_the_div_level_for_the_next_edge() {
  let mut apu = APU::new(SystemMode::Dmg);
  apu.tick(TCycles(4), true);
  let state = apu.snapshot();
  let mut restored = APU::new(SystemMode::Dmg);
  restored.restore(state);
  let before = restored.frame_step;
  restored.tick(TCycles(4), false);
  assert_eq!(restored.frame_step, (before + 1) & 7);
}
