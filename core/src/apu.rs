//! Game Boy APU (audio processing unit) — DMG behavior.
//!
//! This is a register/timing model, not a synthesizer: it tracks the APU
//! register file, the power flag, the DIV-APU frame sequencer, length
//! counters (with the DMG extra-clocking quirks), the CH1 sweep, volume
//! envelopes, and the wave channel's playback position. The channel outputs
//! are mixed into 44.1 kHz stereo samples (`mixer.rs`). The Blargg
//! `dmg_sound` test ROMs check register read-back, `NR52` status bits, and
//! wave-RAM access behavior.
//!
//! Timing reference: Pan Docs "Audio", "Audio Registers", "Audio Details".
//! The `cycles` passed to [`Apu::tick`] are T-cycles (4.194304 MHz clocks).
use crate::engine::SaveStateError;

use crate::SystemMode;
use crate::time::TCycles;
use std::debug_assert_matches;

/// Read-back masks for `$FF10`-`$FF3F` (indexed by `addr - 0xFF10`).
/// APU register reads return `stored | mask`; wave RAM reads back freely.
mod channel;
mod frame;
mod mixer;
#[cfg(test)]
mod tests;

const READ_MASK: [u8; 0x30] = [
  // $FF10-$FF14: NR10-NR14
  0x80, 0x3F, 0x00, 0xFF, 0xBF, // $FF15 (unused)
  0xFF, // $FF16-$FF19: NR21-NR24
  0x3F, 0x00, 0xFF, 0xBF, // $FF1A-$FF1E: NR30-NR34
  0x7F, 0xFF, 0x9F, 0xFF, 0xBF, // $FF1F (unused)
  0xFF, // $FF20-$FF23: NR41-NR44
  0xFF, 0x00, 0x00, 0xBF,
  // $FF24-$FF26: NR50-NR52 (NR52 handled specially; mask kept for reference)
  0x00, 0x00, 0x70, // $FF27-$FF2F (unused)
  0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
  // $FF30-$FF3F: wave RAM (freely readable)
  0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
  0x00, 0x00, 0x00,
];

/// Length-counter capacities per channel (CH1, CH2, CH3, CH4). Only CH3
/// reaches 256: NR31's length field is a full 8 bits, while NR11, NR21
/// and NR41 keep it in their low 6 bits (Pan Docs NR11/NR21/NR31/NR41;
/// cf. Pan Docs "Audio" "Length timer": the counter runs to 64 on CH1,
/// CH2, CH4 and 256 on CH3).
const MAX_LEN: [u16; 4] = [64, 64, 256, 64];

/// T-cycles per DIV-APU frame-sequencer step (512 Hz).
const FRAME_STEP_CYCLES: u32 = 8192;

/// Most T-cycles one synthesis span covers: keeps `MAX_RATE_HZ * span` within `u32`.
const MAX_SPAN: u32 = 1 << 15;

/// The T-cycle clock the resampler assumes unless the host sets another: the
/// hardware's 4.194304 MHz.
pub const DEFAULT_CLOCK_HZ: u32 = 4_194_304;
/// The range a host may set the clock to: about 5% either side of the hardware.
pub const MIN_CLOCK_HZ: u32 = 4_000_000;
pub const MAX_CLOCK_HZ: u32 = 4_400_000;

/// The output sample rate the resampler starts at: 44.1 kHz.
pub const DEFAULT_RATE_HZ: u32 = 44_100;
/// The range a host may set the output rate to: the audio device rates in use,
/// up to 96 kHz. Above that, `MAX_RATE_HZ * MAX_SPAN` would overflow `u32`.
pub const MIN_RATE_HZ: u32 = 8_000;
pub const MAX_RATE_HZ: u32 = 96_000;

/// Ceiling on pending mixed audio (2 s of stereo `i16`): a stalled
/// consumer cannot grow APU memory without bound. Overflow drops the
/// oldest frames first (audio-appropriate: glitch, don't balloon).
const MAX_PENDING_SAMPLES: usize = 2 * 44_100 * 2;

#[allow(clippy::struct_excessive_bools, clippy::upper_case_acronyms)] // Hardware flags; the name is the hardware's.
#[derive(Clone)]
pub(crate) struct APU {
  /// NR52 bit 7: APU powered.
  power: bool,
  /// Behaving as CGB hardware. Gates the model-specific quirks: CGB ignores
  /// length-register writes while powered off and resets the length counters
  /// on power-up (Pan Docs NR52 fn.1: the `NRx1` length timers survive power
  /// off on *monochrome* only), and on CGB wave-RAM accesses during playback
  /// hit the byte CH3 is reading instead of returning $FF (Pan Docs
  /// FF30-FF3F).
  cgb: bool,
  /// Stored register values for `$FF10`-`$FF3F` (wave RAM included).
  /// NR52 itself is not stored here; its read value is composed.
  regs: [u8; 0x30],

  /// Live length counters per channel.
  len: [u16; 4],
  /// Length-enable flags (`NRx4` bit 6) per channel.
  len_enabled: [bool; 4],
  /// Channel active flags (NR52 bits 0-3) per channel.
  chan_on: [bool; 4],

  /// Frame-sequencer state: index of the *next* step to execute (0-7),
  /// and T-cycles accumulated toward it.
  frame_step: u8,
  frame_cycles: u32,
  /// Total T-cycles elapsed (for wave-RAM access coincidence).
  t_cycles: u64,

  // ---- CH1 sweep ----
  sweep_timer: u8,
  sweep_enabled: bool,
  sweep_shadow: u16,
  /// A subtraction sweep calculation has run since the last trigger.
  /// Clearing NR10's direction bit afterwards disables CH1 (hardware quirk).
  sweep_neg_used: bool,

  // ---- Envelopes (CH1, CH2, CH4; CH3 has fixed output levels) ----
  env_vol: [u8; 4],
  env_timer: [u8; 4],

  // ---- Wave channel (CH3) ----
  /// Sample index (0-31) of the most recently read sample. Reset to 0
  /// on trigger; the first read after triggering yields index 1.
  wave_pos: u8,
  /// Master-clock time of the next scheduled sample read.
  wave_next: u64,
  /// Master-clock time of the most recent sample read.
  wave_last: u64,
  /// A sample has been read since the last trigger.
  wave_fired: bool,
  /// Last sample read (output buffer; cleared on power-off).
  wave_buf: u8,

  // ---- Synthesis (oscillators + mixer; timing model above drives them) ----
  /// Square duty position (0-7) and T-cycles left in the current step.
  sq_step: [u8; 2],
  sq_timer: [u32; 2],
  /// Noise LFSR (15-bit) and master-clock accumulator toward the next step.
  lfsr: u16,
  noise_m_acc: u32,
  /// Mixer: running sums/count for the current output sample window,
  /// kept per side (no downmixing: frontends receive true stereo).
  mix_sum_l: u32,
  mix_sum_r: u32,
  mix_count: u32,
  /// Resample accumulator: `rate_hz` samples per second out of `clock_hz`
  /// T-cycles.
  res_acc: u32,
  /// T-cycles per second the host runs the core at, for the resampler. The
  /// output stays at `rate_hz` per second of the host's time, so a host that
  /// runs faster than the hardware keeps its audio from piling up. Not saved:
  /// the host sets it again every tick.
  clock_hz: u32,
  /// Output samples per second of the host's time: the rate of the audio
  /// device the host plays them on. Not saved, like `clock_hz`.
  rate_hz: u32,
  /// Whether the oscillators and mixer run. Off, the registers and timers still
  /// advance, so the game behaves the same, but no samples are made. Not saved:
  /// the host sets it.
  audio_on: bool,
  /// Mixed stereo frames (44.1 kHz `i16` L,R interleaved) since the
  /// last drain.
  samples: Vec<i16>,

  // ---- Synthesis cache (not serialised; derived from the state above) ----
  /// Whether `synth_gains` and `synth_budget` describe the current state.
  /// Anything that changes a DAC level, a timer period or the channel gating
  /// clears it; the next synthesis step refreshes it.
  synth_valid: bool,
  /// [`APU::mix_gains`] for the current state.
  synth_gains: (u32, u32),
  /// T-cycles that can be mixed in one step with no timer event inside and
  /// no more than one resampler emit, at the end. Counts down as they run.
  synth_budget: u32,
  /// T-cycles ticked but not yet synthesised. The oscillators and the mixer
  /// only affect the rest of the machine through the samples, so they catch
  /// up in one batch ([`APU::flush_synth`]) rather than per tick: before
  /// anything changes what they depend on (a frame-sequencer step, a wave
  /// read, a register write) and before the samples, the CGB PCM readback or
  /// a snapshot are observed.
  pending: u32,
}

impl APU {
  pub fn new(mode: SystemMode) -> Self {
    Self {
      power: false,
      cgb: mode == SystemMode::Cgb,
      regs: [0u8; 0x30],
      len: [0u16; 4],
      len_enabled: [false; 4],
      chan_on: [false; 4],
      frame_step: 0,
      frame_cycles: 0,
      t_cycles: 0,
      sweep_timer: 0,
      sweep_enabled: false,
      sweep_shadow: 0,
      sweep_neg_used: false,
      env_vol: [0u8; 4],
      env_timer: [0u8; 4],
      wave_pos: 0,
      wave_next: u64::MAX,
      wave_last: 0,
      wave_fired: false,
      wave_buf: 0,
      sq_step: [0u8; 2],
      sq_timer: [0u32; 2],
      lfsr: 0x7FFF,
      noise_m_acc: 0,
      mix_sum_l: 0,
      mix_sum_r: 0,
      mix_count: 0,
      res_acc: 0,
      clock_hz: DEFAULT_CLOCK_HZ,
      rate_hz: DEFAULT_RATE_HZ,
      audio_on: true,
      samples: Vec::new(),
      synth_valid: false,
      synth_gains: (0, 0),
      synth_budget: 0,
      pending: 0,
    }
  }

  /// The APU as the boot ROM leaves it at $0100 (Pan Docs "Power Up
  /// Sequence"): powered on, with channel 1 still on from the boot sound,
  /// its envelope decayed to silence. Mooneye boot_hwio-dmgABCmgb.
  pub fn post_boot(mode: SystemMode) -> Self {
    let mut apu = Self::new(mode);
    apu.power = true;
    for (addr, value) in [
      (0xFF10, 0x80),
      (0xFF11, 0x80),
      (0xFF12, 0xF3),
      (0xFF24, 0x77),
      (0xFF25, 0xF3),
    ] {
      apu.regs[Self::idx(addr)] = value;
    }
    apu.chan_on[0] = true;
    apu
  }

  // ============================================================
  // Register access
  // ============================================================

  /// Register-file index for an APU address (`addr - 0xFF10`).
  const fn idx(addr: u16) -> usize {
    (addr - 0xFF10) as usize
  }

  pub fn read(&self, addr: u16) -> u8 {
    debug_assert_matches!(
      addr,
      0xFF10..=0xFF3F,
      "APU read out of range: {addr:#06X}"
    );
    match addr {
      0xFF10..=0xFF25 => {
        let i = Self::idx(addr);
        self.regs[i] | READ_MASK[i]
      }
      0xFF26 => {
        // NR52: bit 7 = power, bits 6-4 read as 1, bits 3-0 = status.
        let mut v = 0x70u8;
        if self.power {
          v |= 0x80;
        }
        for (i, on) in self.chan_on.iter().enumerate() {
          if *on {
            v |= 1 << i;
          }
        }
        v
      }
      0xFF30..=0xFF3F => {
        if self.chan_on[2] {
          if self.cgb {
            // CGB: the byte accessed is the one CH3 is currently reading,
            // at all times (Pan Docs FF30-FF3F: "On other consoles, the
            // byte accessed will be the one CH3 is currently reading").
            self.regs[0x20 + (self.wave_pos / 2) as usize]
          } else if self.wave_readable() {
            // DMG: accessible only in the window after CH3's sample read;
            // otherwise returns $FF.
            self.regs[0x20 + (self.wave_pos / 2) as usize]
          } else {
            0xFF
          }
        } else {
          self.regs[Self::idx(addr)]
        }
      }
      // Unused range and unmapped: read back $FF.
      _ => 0xFF,
    }
  }

  #[allow(clippy::too_many_lines)] // One arm per register address; splitting would scatter the map.
  pub fn write(&mut self, addr: u16, value: u8) {
    debug_assert_matches!(
      addr,
      0xFF10..=0xFF3F,
      "APU write out of range: {addr:#06X}"
    );
    self.flush_synth();
    self.synth_valid = false;
    match addr {
      0xFF26 => {
        // NR52: only bit 7 is writable (power).
        let on = value & 0x80 != 0;
        if on == self.power {
          return;
        }
        self.power = on;
        if on {
          // Powering on does not restore registers (they were cleared
          // when powered off). It resets the DIV-APU frame sequencer so
          // the next step occurs exactly one step period later (Blargg
          // test 07: "Powering up APU MODs next frame time with 8192",
          // "resets 128 Hz sweep divider"). A redundant $80 write while
          // already on leaves the phase untouched. The sample buffer is
          // cleared; the wave index is left alone.
          self.frame_step = 0;
          self.frame_cycles = 0;
          self.wave_buf = 0;
          // CGB resets the length counters to full on power-up; DMG leaves
          // them untouched (Pan Docs NR52 fn.1: on monochrome the NRx1
          // length timers survive power off and are not reset by power up).
          // Blargg cgb_sound test 08 ("length ctr during power") requires
          // the CGB split.
          if self.cgb {
            self.len = MAX_LEN;
          }
        } else {
          // Powering off clears all registers $FF10-$FF25 (wave RAM is
          // unaffected), turns channels off, and clears length-enable.
          for r in self.regs.iter_mut().take(0x20) {
            *r = 0;
          }
          self.chan_on = [false; 4];
          self.len_enabled = [false; 4];
          self.sweep_enabled = false;
          self.sweep_neg_used = false;
          self.wave_buf = 0;
          // The square channels' duty positions reset here, not on trigger.
          self.sq_step = [0; 2];
          // Drop any unsent mixed audio; the mixer restarts from silence.
          self.samples.clear();
          self.mix_sum_l = 0;
          self.mix_sum_r = 0;
          self.mix_count = 0;
          self.res_acc = 0;
        }
      }
      0xFF10..=0xFF25 => {
        if !self.power {
          // While powered off, register writes are ignored. The lone
          // exception is the length registers (NR11/NR21/NR31/NR41), and
          // only on a DMG: monochrome keeps them writable while off,
          // updating the live counters (the stored bytes still read back
          // clear). CGB ignores them entirely — power-up resets the
          // counters to full (Pan Docs NR52 fn.1; Blargg cgb_sound
          // tests 08 and 11). Even powered off the counter loads
          // `capacity - written field`, not the written field itself:
          // Pan Docs "Audio" "Length timer" (fn: "the length timer is
          // inverted when written, and that ticks down until it reaches
          // 0"), with 6 bits coming from NR11/NR21/NR41 and all 8 from
          // NR31.
          if !self.cgb {
            match addr {
              0xFF11 => self.len[0] = 64 - u16::from(value & 0x3F),
              0xFF16 => self.len[1] = 64 - u16::from(value & 0x3F),
              0xFF1B => self.len[2] = 256 - u16::from(value),
              0xFF20 => self.len[3] = 64 - u16::from(value & 0x3F),
              _ => {}
            }
          }
          return;
        }
        // DAC-off writes turn the channel off immediately.
        match addr {
          0xFF12 => {
            self.regs[Self::idx(addr)] = value;
            if value & 0xF8 == 0 {
              self.chan_on[0] = false;
            }
            return;
          }
          0xFF17 => {
            self.regs[Self::idx(addr)] = value;
            if value & 0xF8 == 0 {
              self.chan_on[1] = false;
            }
            return;
          }
          0xFF1A => {
            self.regs[Self::idx(addr)] = value;
            if value & 0x80 == 0 {
              self.chan_on[2] = false;
            }
            return;
          }
          0xFF21 => {
            self.regs[Self::idx(addr)] = value;
            if value & 0xF8 == 0 {
              self.chan_on[3] = false;
            }
            return;
          }
          // Sweep direction quirk: clearing the direction bit after a
          // subtraction calculation ran disables CH1 immediately. This
          // is hardware, not a bug in the write handler — Pan Docs
          // "Audio Details" "Obscure Behavior": "Clearing the sweep
          // direction bit in NR10 after at least one sweep calculation
          // has been made using the substraction mode since the last
          // trigger causes the channel to be immediately disabled.
          // This prevents you from having the sweep lower the frequency
          // then raise the frequency without a trigger in between."
          0xFF10 => {
            let old = self.regs[Self::idx(addr)];
            self.regs[Self::idx(addr)] = value;
            if old & 0x08 != 0 && value & 0x08 == 0 && self.sweep_neg_used {
              self.chan_on[0] = false;
            }
            return;
          }
          // Length registers reload the live counter at once, storing
          // the same `capacity - written field` inversion the powered-off
          // path uses: Pan Docs "Audio" "Length timer" (the timer "is
          // inverted when written, and that ticks down until it reaches
          // 0"), so NR11/NR21/NR41 contribute 6 bits of it and NR31 all
          // 8.
          0xFF11 => {
            self.regs[Self::idx(addr)] = value;
            self.len[0] = 64 - u16::from(value & 0x3F);
            return;
          }
          0xFF16 => {
            self.regs[Self::idx(addr)] = value;
            self.len[1] = 64 - u16::from(value & 0x3F);
            return;
          }
          0xFF1B => {
            self.regs[Self::idx(addr)] = value;
            self.len[2] = 256 - u16::from(value);
            return;
          }
          0xFF20 => {
            self.regs[Self::idx(addr)] = value;
            self.len[3] = 64 - u16::from(value & 0x3F);
            return;
          }
          0xFF14 => {
            self.regs[Self::idx(addr)] = value;
            self.write_nrx4(0, value);
            return;
          }
          0xFF19 => {
            self.regs[Self::idx(addr)] = value;
            self.write_nrx4(1, value);
            return;
          }
          0xFF1E => {
            self.regs[Self::idx(addr)] = value;
            self.write_nrx4(2, value);
            return;
          }
          0xFF23 => {
            self.regs[Self::idx(addr)] = value;
            self.write_nrx4(3, value);
            return;
          }
          _ => {}
        }
        self.regs[Self::idx(addr)] = value;
      }
      0xFF30..=0xFF3F => {
        // Wave RAM is always accessible while CH3 is off. While CH3 is
        // active, the access hits the byte CH3 is currently reading.
        // On DMG this is gated to the readable window (Pan Docs FF30-FF3F:
        // "on monochrome consoles, wave RAM can only be accessed on the
        // same cycle that CH3 does"); on CGB it always lands (the byte
        // CH3 is currently reading).
        if self.chan_on[2] {
          if self.cgb || self.wave_readable() {
            let i = 0x20 + (self.wave_pos / 2) as usize;
            self.regs[i] = value;
          }
          return;
        }
        self.regs[Self::idx(addr)] = value;
      }
      // Unused range and unmapped: writes ignored.
      _ => {}
    }
  }

  // ============================================================
  // Synthesis: oscillators, DAC mixing, 44.1 kHz output
  // ============================================================

  /// Square duty patterns, 12.5 / 25 / 50 / 75 %. Bit `step` (0-7)
  /// is the current output level.
  const DUTY: [u8; 4] = [0b0000_0001, 0b1000_0001, 0b1000_0111, 0b0111_1110];

  // ============================================================
  // Timing
  // ============================================================

  /// Advance the APU by `cycles` T-cycles.
  ///
  /// Everything the CPU can see (the registers, length counters, channel
  /// status, the wave read window) advances here. The oscillators and mixer
  /// only accumulate into `pending`, and catch up before something they
  /// depend on changes.
  /// The T-cycles per second the host runs the core at, which the resampler
  /// divides by, clamped to the range the host may use.
  pub fn set_clock_hz(&mut self, hz: u32) {
    self.clock_hz = hz.clamp(MIN_CLOCK_HZ, MAX_CLOCK_HZ);
  }

  /// The output sample rate, clamped to the range a host may use. The host
  /// sets it to the rate its audio device runs at.
  pub fn set_rate_hz(&mut self, hz: u32) {
    self.rate_hz = hz.clamp(MIN_RATE_HZ, MAX_RATE_HZ);
  }

  /// Turn the oscillators and mixer on or off. Off, the core runs the same
  /// instructions and timers but makes no samples, which is faster. Turning it
  /// off first mixes what is owed, so the audio stops cleanly.
  pub fn set_audio_enabled(&mut self, on: bool) {
    if !on {
      self.flush_synth();
    }
    self.audio_on = on;
    self.synth_valid = false;
  }

  pub fn tick(&mut self, cycles: TCycles) {
    let cycles = cycles.0;
    self.t_cycles += u64::from(cycles);

    // ---- Wave timer (master-clock domain) ----
    // The frame sequencer (DIV-APU) keeps running regardless of power,
    // but wave playback only advances while powered with CH3 active.
    if self.power && self.chan_on[2] && self.wave_next <= self.t_cycles {
      self.flush_synth();
      let end = self.master_now();
      while self.wave_next <= end {
        self.synth_valid = false;
        let at = self.wave_next;
        self.step_wave();
        self.wave_last = at;
        self.wave_fired = true;
        // Period changes (NR33/NR34) take effect from the next read on.
        self.wave_next = at + self.wave_period_m().max(2);
      }
    }

    // ---- Frame sequencer ----
    // The step index advances regardless of power so the DIV-APU phase
    // does not freeze while the APU is off (as on hardware, where the
    // counter is independent of NR52 — Pan Docs NR52: turning the APU
    // off does not affect the DIV-APU counter); the steps themselves
    // (length counters, envelopes, sweep) only run while powered.
    //
    // Deliberate simplification: the accumulator below is free-running and
    // untied from the real system counter. Hardware feeds DIV-APU from DIV
    // bit 4 going 1 -> 0, so a write to $FF04 (which clears DIV and can
    // force a falling edge), a STOP, or a CGB speed switch shifts its
    // phase (Pan Docs "Audio Details" "DIV-APU": "the counter can be made
    // to increase faster by writing to `DIV` while its relevant bit is
    // set"). None of those events reach the phase here; only an NR52
    // power-on resets it (see the $FF26 write path).
    self.frame_cycles += cycles;
    if self.frame_cycles >= FRAME_STEP_CYCLES {
      // Unpowered, nothing here changes the synthesis, so it only catches
      // up often enough that `pending` stays far from overflowing.
      if self.power || self.pending >= MAX_SPAN {
        self.flush_synth();
      }
      while self.frame_cycles >= FRAME_STEP_CYCLES {
        self.frame_cycles -= FRAME_STEP_CYCLES;
        if self.power {
          self.synth_valid = false;
          let step = self.frame_step;
          self.clock_frame_step(step);
        }
        self.frame_step = (self.frame_step + 1) & 7;
      }
    }

    // Oscillators + mixer run on the same T-cycles, later.
    self.pending += cycles;
  }

  /// Run the oscillators and mixer over the T-cycles ticked since the last
  /// catch-up. Nothing they depend on changes inside that span (every
  /// change calls this first), so one run is the same as one per tick.
  pub(super) fn flush_synth(&mut self) {
    let pending = std::mem::take(&mut self.pending);
    if !self.audio_on {
      // Nothing listens: the oscillators and mixer are skipped altogether.
      return;
    }
    self.run_synth(pending);
  }
}

impl APU {
  /// Snapshot the APU: register file, per-channel timers and envelopes,
  /// the frame sequencer, the wave channel, the synthesis accumulators,
  /// and the pending audio buffer.
  ///
  /// The audio buffer is part of the snapshot so a restored state keeps
  /// whatever had been mixed but not yet drained; dropping it would make
  /// the restored audio stream click where the original was continuous.
  ///
  /// Fixed arrays wider than serde's own 32-element impls become boxed
  /// slices here (see [`crate::save_state::fixed`] for the way back).
  pub(crate) fn snapshot(&self) -> ApuSaveState {
    if self.pending != 0 {
      // Catch up a copy: the engine snapshots through a shared borrow.
      let mut caught_up = self.clone();
      caught_up.flush_synth();
      return caught_up.snapshot();
    }
    ApuSaveState {
      power: self.power,
      cgb: self.cgb,
      regs: self.regs.into(),
      len: self.len.into(),
      len_enabled: self.len_enabled.into(),
      chan_on: self.chan_on.into(),
      frame_step: self.frame_step,
      frame_cycles: self.frame_cycles,
      t_cycles: self.t_cycles,
      sweep_timer: self.sweep_timer,
      sweep_enabled: self.sweep_enabled,
      sweep_shadow: self.sweep_shadow,
      sweep_neg_used: self.sweep_neg_used,
      env_vol: self.env_vol.into(),
      env_timer: self.env_timer.into(),
      wave_pos: self.wave_pos,
      wave_next: self.wave_next,
      wave_last: self.wave_last,
      wave_fired: self.wave_fired,
      wave_buf: self.wave_buf,
      sq_step: self.sq_step.into(),
      sq_timer: self.sq_timer.into(),
      lfsr: self.lfsr,
      noise_m_acc: self.noise_m_acc,
      mix_sum_l: self.mix_sum_l,
      mix_sum_r: self.mix_sum_r,
      mix_count: self.mix_count,
      res_acc: self.res_acc,
      samples: self.samples.clone(),
    }
  }

  /// Check a snapshot against this APU before any of it is applied. The
  /// per-channel arrays must match this APU's sizes, and the step counters
  /// must be in range: the channel code adds to them as `u8`s and indexes
  /// with them. Returns the offending field's name.
  pub(crate) fn check_snapshot(
    &self,
    state: &ApuSaveState,
  ) -> Result<(), SaveStateError> {
    let sizes = [
      ("apu.regs", state.regs.len() == self.regs.len()),
      ("apu.len", state.len.len() == self.len.len()),
      (
        "apu.len_enabled",
        state.len_enabled.len() == self.len_enabled.len(),
      ),
      ("apu.chan_on", state.chan_on.len() == self.chan_on.len()),
      ("apu.env_vol", state.env_vol.len() == self.env_vol.len()),
      (
        "apu.env_timer",
        state.env_timer.len() == self.env_timer.len(),
      ),
      ("apu.sq_step", state.sq_step.len() == self.sq_step.len()),
      ("apu.sq_timer", state.sq_timer.len() == self.sq_timer.len()),
    ];
    if let Some((field, _)) = sizes.iter().find(|(_, same)| !same) {
      return Err(SaveStateError::Invalid { field });
    }
    if u64::from(state.res_acc) >= u64::from(MAX_CLOCK_HZ) {
      return Err(SaveStateError::Invalid {
        field: "apu.res_acc",
      });
    }
    if state.frame_step >= 8 {
      return Err(SaveStateError::Invalid {
        field: "apu.frame_step",
      });
    }
    if state.wave_pos >= 32 {
      return Err(SaveStateError::Invalid {
        field: "apu.wave_pos",
      });
    }
    if state.sq_step.iter().any(|&step| step >= 8) {
      return Err(SaveStateError::Invalid {
        field: "apu.sq_step",
      });
    }
    Ok(())
  }

  /// Restore the APU. [`APU::check_snapshot`] must have passed for `state`.
  pub(crate) fn restore(&mut self, state: ApuSaveState) {
    self.power = state.power;
    self.cgb = state.cgb;
    self.regs.copy_from_slice(&state.regs);
    self.len.copy_from_slice(&state.len);
    self.len_enabled.copy_from_slice(&state.len_enabled);
    self.chan_on.copy_from_slice(&state.chan_on);
    self.frame_step = state.frame_step;
    self.frame_cycles = state.frame_cycles;
    self.t_cycles = state.t_cycles;
    self.sweep_timer = state.sweep_timer;
    self.sweep_enabled = state.sweep_enabled;
    self.sweep_shadow = state.sweep_shadow;
    self.sweep_neg_used = state.sweep_neg_used;
    self.env_vol.copy_from_slice(&state.env_vol);
    self.env_timer.copy_from_slice(&state.env_timer);
    self.wave_pos = state.wave_pos;
    self.wave_next = state.wave_next;
    self.wave_last = state.wave_last;
    self.wave_fired = state.wave_fired;
    self.wave_buf = state.wave_buf;
    self.sq_step.copy_from_slice(&state.sq_step);
    self.sq_timer.copy_from_slice(&state.sq_timer);
    self.lfsr = state.lfsr;
    self.noise_m_acc = state.noise_m_acc;
    self.mix_sum_l = state.mix_sum_l;
    self.mix_sum_r = state.mix_sum_r;
    self.mix_count = state.mix_count;
    self.res_acc = state.res_acc;
    self.samples = state.samples;
    self.synth_valid = false;
    self.pending = 0;
  }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct ApuSaveState {
  power: bool,
  cgb: bool,
  regs: Box<[u8]>,
  len: Box<[u16]>,
  len_enabled: Box<[bool]>,
  chan_on: Box<[bool]>,
  frame_step: u8,
  frame_cycles: u32,
  t_cycles: u64,
  sweep_timer: u8,
  sweep_enabled: bool,
  sweep_shadow: u16,
  sweep_neg_used: bool,
  env_vol: Box<[u8]>,
  env_timer: Box<[u8]>,
  wave_pos: u8,
  wave_next: u64,
  wave_last: u64,
  wave_fired: bool,
  wave_buf: u8,
  sq_step: Box<[u8]>,
  sq_timer: Box<[u32]>,
  lfsr: u16,
  noise_m_acc: u32,
  mix_sum_l: u32,
  mix_sum_r: u32,
  mix_count: u32,
  res_acc: u32,
  samples: Vec<i16>,
}
