//! Game Boy APU (audio processing unit) — DMG behavior.
//!
//! This is a register/timing model, not a synthesizer: it tracks the APU
//! register file, the power flag, the DIV-APU frame sequencer, length
//! counters (with the DMG extra-clocking quirks), the CH1 sweep, volume
//! envelopes, and the wave channel's playback position. No audio is
//! produced; the goal is for the Blargg `dmg_sound` test ROMs to observe
//! correct register read-back, `NR52` status bits, and wave-RAM access
//! behavior.
//!
//! Timing reference: Pan Docs "Audio", "Audio Registers", "Audio Details".
//! The `cycles` passed to [`Apu::tick`] are T-cycles (4.194304 MHz clocks).

use crate::SystemMode;
use crate::time::TCycles;
use std::debug_assert_matches;

/// Read-back masks for `$FF10`-`$FF3F` (indexed by `addr - 0xFF10`).
/// APU register reads return `stored | mask`; wave RAM reads back freely.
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

/// Ceiling on pending mixed audio (2 s of stereo `i16`): a stalled
/// consumer cannot grow APU memory without bound. Overflow drops the
/// oldest frames first (audio-appropriate: glitch, don't balloon).
const MAX_PENDING_SAMPLES: usize = 2 * 44_100 * 2;

pub(crate) struct APU {
  /// NR52 bit 7: APU powered.
  pub(crate) power: bool,
  /// Behaving as CGB hardware. Gates the model-specific quirks: CGB ignores
  /// length-register writes while powered off and resets the length counters
  /// on power-up (Pan Docs NR52 fn.1: the NRx1 length timers survive power
  /// off on *monochrome* only), and on CGB wave-RAM accesses during playback
  /// hit the byte CH3 is reading instead of returning $FF (Pan Docs
  /// FF30-FF3F).
  pub(crate) cgb: bool,
  /// Stored register values for `$FF10`-`$FF3F` (wave RAM included).
  /// NR52 itself is not stored here; its read value is composed.
  pub(crate) regs: [u8; 0x30],

  /// Live length counters per channel.
  pub(crate) len: [u16; 4],
  /// Length-enable flags (`NRx4` bit 6) per channel.
  pub(crate) len_enabled: [bool; 4],
  /// Channel active flags (NR52 bits 0-3) per channel.
  pub(crate) chan_on: [bool; 4],

  /// Frame-sequencer state: index of the *next* step to execute (0-7),
  /// and T-cycles accumulated toward it.
  pub(crate) frame_step: u8,
  pub(crate) frame_cycles: u32,
  /// Total T-cycles elapsed (for wave-RAM access coincidence).
  pub(crate) t_cycles: u64,

  // ---- CH1 sweep ----
  pub(crate) sweep_timer: u8,
  pub(crate) sweep_enabled: bool,
  pub(crate) sweep_shadow: u16,
  /// A subtraction sweep calculation has run since the last trigger.
  /// Clearing NR10's direction bit afterwards disables CH1 (hardware quirk).
  pub(crate) sweep_neg_used: bool,

  // ---- Envelopes (CH1, CH2, CH4; CH3 has fixed output levels) ----
  pub(crate) env_vol: [u8; 4],
  pub(crate) env_timer: [u8; 4],

  // ---- Wave channel (CH3) ----
  /// Sample index (0-31) of the most recently read sample. Reset to 0
  /// on trigger; the first read after triggering yields index 1.
  pub(crate) wave_pos: u8,
  /// Master-clock time of the next scheduled sample read.
  pub(crate) wave_next: u64,
  /// Master-clock time of the most recent sample read.
  pub(crate) wave_last: u64,
  /// A sample has been read since the last trigger.
  pub(crate) wave_fired: bool,
  /// Last sample read (output buffer; cleared on power-off).
  pub(crate) wave_buf: u8,

  // ---- Synthesis (oscillators + mixer; timing model above drives them) ----
  /// Square duty position (0-7) and T-cycles left in the current step.
  pub(crate) sq_step: [u8; 2],
  pub(crate) sq_timer: [u32; 2],
  /// Noise LFSR (15-bit) and master-clock accumulator toward the next step.
  pub(crate) lfsr: u16,
  pub(crate) noise_m_acc: u32,
  /// Mixer: running sums/count for the current output sample window,
  /// kept per side (no downmixing: frontends receive true stereo).
  pub(crate) mix_sum_l: u32,
  pub(crate) mix_sum_r: u32,
  pub(crate) mix_count: u32,
  /// Resample accumulator: `44_100` Hz out of `4_194_304` T-cycles.
  pub(crate) res_acc: u32,
  /// Mixed stereo frames (44.1 kHz `i16` L,R interleaved) since the
  /// last drain.
  pub(crate) samples: Vec<i16>,
}

/// Options for building an [`APU`].
pub struct APUOptions {
  /// Which hardware the APU behaves as (DMG or CGB).
  pub mode: SystemMode,
}

impl APUOptions {
  /// DMG (the default for DMG-only and boot ROM contexts).
  #[allow(dead_code)]
  pub const DMG: Self = Self {
    mode: SystemMode::Dmg,
  };
  /// CGB (the mode used when the cartridge's CGB flag is set).
  #[allow(dead_code)]
  pub const CGB: Self = Self {
    mode: SystemMode::Cgb,
  };
}

impl APU {
  pub fn new(opts: APUOptions) -> Self {
    Self {
      power: false,
      cgb: opts.mode == SystemMode::Cgb,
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
      samples: Vec::new(),
    }
  }

  // ============================================================
  // Register access
  // ============================================================

  /// Register-file index for an APU address (`addr - 0xFF10`).
  const fn idx(addr: u16) -> usize {
    (addr - 0xFF10) as usize
  }

  /// Is this channel's DAC on? Pan Docs "Audio Details" "DACs":
  /// "Channel x's DAC is enabled if and only if `[NRx2] & $F8 != 0`;
  /// the exception is CH3, whose DAC is directly controlled by bit 7
  /// of NR30 instead."
  ///
  /// Only the upper five bits matter, so a volume-0 *increasing*
  /// envelope (`NRx2` = $08, DAC left on, channel playable at silence)
  /// still counts as on, while a volume-0 *decreasing* one ($00) turns
  /// both off (Pan Docs NR12: "Setting bits 3-7 of this register all to
  /// 0 (initial volume = 0, envelope = decreasing) turns the DAC off").
  /// The envelope moving the *current* volume to 0 never turns either
  /// off — it does not touch NRx2 (Pan Docs "Audio Details" "DACs").
  fn dac_on(&self, ch: usize) -> bool {
    match ch {
      0 => self.regs[Self::idx(0xFF12)] & 0xF8 != 0,
      1 => self.regs[Self::idx(0xFF17)] & 0xF8 != 0,
      2 => self.regs[Self::idx(0xFF1A)] & 0x80 != 0,
      _ => self.regs[Self::idx(0xFF21)] & 0xF8 != 0,
    }
  }

  fn freq(&self) -> u16 {
    // CH1 frequency (NR13 + NR14 low 3 bits); used by the sweep.
    u16::from(self.regs[Self::idx(0xFF13)])
      | (u16::from(self.regs[Self::idx(0xFF14)] & 0x07) << 8)
  }

  fn wave_freq(&self) -> u16 {
    u16::from(self.regs[Self::idx(0xFF1D)])
      | (u16::from(self.regs[Self::idx(0xFF1E)] & 0x07) << 8)
  }

  /// Master-clock time now. [`Apu::tick`] receives [`TCycles`] where
  /// 1 T-cycle = 1 master clock (see `crate::time`), so this is just the
  /// accumulated tick count.
  fn master_now(&self) -> u64 {
    self.t_cycles
  }

  /// Wave sample period in master clocks: `2 * (2048 - freq)`.
  ///
  /// The wave period divider is clocked at 2,097,152 Hz (half the 4.194304
  /// MHz master clock, i.e. 2 master clocks per divider tick). Each full
  /// period spans `2048 - freq` divider ticks, so in master clocks that is
  /// `2 * (2048 - freq)`. (Pan Docs FF1D: wave divider clocked at 2097152
  /// Hz; the sample rate is `2097152 / (2048 - period_value)`.)
  fn wave_period_m(&self) -> u64 {
    let f = self.wave_freq();
    2 * u64::from(2048 - f.min(2047))
  }

  /// Wave RAM is accessible only in the same master clock as each
  /// sample read on a DMG (1 master clock). Outside it, reads return $FF
  /// and writes are ignored; inside it, the access hits the byte CH3
  /// most recently read, regardless of the addressed byte.
  fn wave_readable(&self) -> bool {
    self.chan_on[2]
      && self.wave_fired
      && self.master_now().wrapping_sub(self.wave_last) < 1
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

  pub fn write(&mut self, addr: u16, value: u8) {
    debug_assert_matches!(
      addr,
      0xFF10..=0xFF3F,
      "APU write out of range: {addr:#06X}"
    );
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

  /// Handle a write to a channel's `NRx4` (trigger / length enable),
  /// including the DMG length extra-clocking quirks.
  fn write_nrx4(&mut self, ch: usize, value: u8) {
    let new_en = value & 0x40 != 0;
    let trigger = value & 0x80 != 0;
    let old_en = self.len_enabled[ch];
    // The DIV-APU "next step" is `frame_step`; length is clocked on even
    // steps, so an odd next step means the length timer is not clocked.
    let next_skips_length = self.frame_step & 1 == 1;

    // Extra clocking: 0 -> 1 length-enable transition while the next
    // frame step does not clock length decrements a nonzero counter at
    // once (and can turn the channel off when not triggering).
    if !old_en && new_en && next_skips_length && self.len[ch] != 0 {
      self.len[ch] -= 1;
      if self.len[ch] == 0 && !trigger {
        self.chan_on[ch] = false;
      }
    }
    self.len_enabled[ch] = new_en;

    if trigger {
      self.trigger(ch, new_en, next_skips_length);
    }
  }

  /// Trigger a channel (`NRx4` bit 7).
  ///
  /// Length handling (Blargg tests 02/03 contract): a trigger never
  /// reloads a nonzero length counter. An expired (zero) counter is
  /// converted to the maximum; if the DIV-APU next step skips the length
  /// clock and length ends up enabled, it starts one short (quirk).
  fn trigger(
    &mut self,
    ch: usize,
    len_now_enabled: bool,
    next_skips_length: bool,
  ) {
    if self.len[ch] == 0 {
      let mut max = MAX_LEN[ch];
      if next_skips_length && len_now_enabled {
        max -= 1;
      }
      self.len[ch] = max;
    }

    match ch {
      0 | 1 | 3 => {
        if !self.dac_on(ch) {
          self.chan_on[ch] = false;
          return;
        }
        self.chan_on[ch] = true;
        // Oscillator phase restarts: duty position to step 0 with a
        // full first step; noise LFSR to all-ones.
        if ch < 2 {
          self.sq_step[ch] = 0;
          self.sq_timer[ch] = self.square_period(ch);
        } else {
          self.lfsr = 0x7FFF;
          self.noise_m_acc = 0;
        }
        // Envelope restarts from the NRx2 settings.
        let nrx2 = match ch {
          0 => self.regs[Self::idx(0xFF12)],
          1 => self.regs[Self::idx(0xFF17)],
          _ => self.regs[Self::idx(0xFF21)],
        };
        self.env_vol[ch] = nrx2 >> 4;
        // A zero envelope period is loaded as 8 (Pan Docs "Audio
        // Details" "Obscure Behavior": "the volume envelope and sweep
        // timers treat a period of 0 as 8"), even though the 64 Hz step
        // below skips the update entirely.
        let mut period = nrx2 & 0x07;
        if period == 0 {
          period = 8;
        }
        // Triggering as the envelope is about to be clocked reloads the
        // timer one higher. Hardware, not a bug: Pan Docs "Audio Details"
        // "Obscure Behavior" — "If a channel is triggered when the DIV-APU
        // next step will clock the volume envelope, the envelope's timer
        // is reloaded with one greater than it would have been." The
        // Blargg `dmg_sound` suite has no envelope-timing ROM; the nearest
        // family member is 07 (len sweep period sync), which tests the
        // same DIV-APU phase interaction for the length and sweep units.
        if self.frame_step == 7 {
          period = period.wrapping_add(1);
        }
        self.env_timer[ch] = period;
        if ch == 0 {
          self.trigger_sweep();
        }
      }
      _ => {
        // Wave channel.
        if !self.dac_on(2) {
          self.chan_on[2] = false;
          return;
        }
        // Retriggering while active corrupts the first wave-RAM bytes on
        // *monochrome* consoles (DMG quirk only) — on CGB the retrigger is
        // clean (Pan Docs FF1E: "On monochrome consoles only,
        // retriggering CH3 while it's about to read a byte from wave RAM
        // causes wave RAM to be corrupted"). The corruption fires only when
        // the retrigger lands exactly 2 master clocks before a scheduled
        // sample read; the corrupted bytes come from the 4-byte group
        // holding sample `(index + 1) >> 1` of the most recently read
        // index. In grid terms the write micro-op offset
        // cancels out, leaving a boundary-exact rule: corrupt iff the next
        // scheduled read is exactly 2 master clocks out.
        if !self.cgb
          && self.chan_on[2]
          && self.wave_next.wrapping_sub(self.master_now()) == 2
        {
          let pos_byte = (((self.wave_pos + 1) >> 1) & 0xF) as usize;
          if pos_byte < 4 {
            let b = self.regs[0x20 + pos_byte];
            self.regs[0x20] = b;
          } else {
            let base = pos_byte & 0x0C;
            let tmp = [
              self.regs[0x20 + base],
              self.regs[0x20 + base + 1],
              self.regs[0x20 + base + 2],
              self.regs[0x20 + base + 3],
            ];
            self.regs[0x20..0x24].copy_from_slice(&tmp);
          }
        }
        self.chan_on[2] = true;
        self.wave_pos = 0;
        self.wave_fired = false;
        // (Re)triggering neither clears nor refreshes the sample buffer:
        // the stale nibble keeps playing until the first sample is read
        // (Pan Docs Audio Details, CH3). The buffer is cleared on power
        // on/off instead (see the NR52 write path).
        // The first sample is read one period after the trigger, plus the
        // fixed `6`-master-clock offset. That `6` is a calibrated
        // constant, not a documented hardware delay: Pan Docs pins the
        // schedule but not the number — "Audio Details" "Wave channel
        // (CH3)" says sample #0 is skipped when CH3 starts up, and
        // NR34's "playback delay" note says a trigger does not begin
        // playback immediately, the stale sample outputting until the
        // channel reads again. The offset absorbs where the write op
        // falls inside the master clock; no unit test pins its value.
        self.wave_next = self.master_now() + 6 + self.wave_period_m().max(2);
        self.wave_last = self.wave_next;
      }
    }
  }

  /// CH1 sweep state reset on trigger, with the immediate
  /// frequency-calculation / overflow check.
  fn trigger_sweep(&mut self) {
    let pace = self.sweep_pace();
    let shift = self.sweep_shift();
    self.sweep_shadow = self.freq();
    // A zero pace disables sweep iterations, but the timer still loads 8
    // — the only zero-period value in the sweep unit that is not "off"
    // (Pan Docs NR10: "if 0 is written to this field, then iterations
    // are instantly disabled"; Pan Docs "Audio Details" "Obscure
    // Behavior": "the volume envelope and sweep timers treat a period
    // of 0 as 8"). The same 0-as-8 reload is repeated uncited in
    // clock_frame_step; the two must stay in step.
    self.sweep_timer = if pace == 0 { 8 } else { pace };
    self.sweep_enabled = pace != 0 || shift != 0;
    self.sweep_neg_used = false;
    if shift != 0 {
      let next = self.sweep_calc();
      if next > 0x7FF {
        self.chan_on[0] = false;
      }
    }
  }

  /// One sweep frequency calculation from the shadow register.
  /// Always calculates (even with a zero step: `shadow >> 0 == shadow`).
  /// Records subtraction use for the NR10 direction-clear quirk.
  fn sweep_calc(&mut self) -> u16 {
    let shift = self.sweep_shift();
    let delta = self.sweep_shadow >> shift;

    if self.sweep_neg() {
      self.sweep_neg_used = true;
      self.sweep_shadow.wrapping_sub(delta)
    } else {
      self.sweep_shadow.wrapping_add(delta)
    }
  }

  /// NR10 sweep pace (bits 6-4) and shift (bits 2-0).
  fn sweep_pace(&self) -> u8 {
    (self.regs[Self::idx(0xFF10)] >> 4) & 0x07
  }

  fn sweep_shift(&self) -> u8 {
    self.regs[Self::idx(0xFF10)] & 0x07
  }

  /// NR10 sweep direction: true = subtract.
  fn sweep_neg(&self) -> bool {
    self.regs[Self::idx(0xFF10)] & 0x08 != 0
  }

  /// Write a freshly swept frequency back to NR13/NR14 (low 11 bits).
  fn set_freq(&mut self, freq: u16) {
    let [lo, hi] = freq.to_le_bytes();
    self.regs[Self::idx(0xFF13)] = lo;
    let flags = self.regs[Self::idx(0xFF14)] & !0x07;
    self.regs[Self::idx(0xFF14)] = flags | (hi & 0x07);
  }

  // ============================================================
  // Synthesis: oscillators, DAC mixing, 44.1 kHz output
  // ============================================================

  /// Square duty patterns, 12.5 / 25 / 50 / 75 %. Bit `step` (0-7)
  /// is the current output level.
  const DUTY: [u8; 4] = [0b0000_0001, 0b1000_0001, 0b1000_0111, 0b0111_1110];

  /// CH1/CH2 frequency from NRx3/NRx4 (11 bits).
  fn square_freq(&self, ch: usize) -> u16 {
    let (lo, hi) = if ch == 0 {
      (0xFF13, 0xFF14)
    } else {
      (0xFF18, 0xFF19)
    };
    u16::from(self.regs[Self::idx(lo)])
      | (u16::from(self.regs[Self::idx(hi)] & 0x07) << 8)
  }

  /// T-cycles per duty step: `(2048 - freq) * 4` (1 MHz timer).
  fn square_period(&self, ch: usize) -> u32 {
    u32::from(2048 - self.square_freq(ch).min(2047)) * 4
  }

  /// Advance square duty positions by one T-cycle.
  fn step_squares(&mut self) {
    for ch in 0..2 {
      if !self.chan_on[ch] {
        continue;
      }
      if self.sq_timer[ch] == 0 {
        self.sq_timer[ch] = self.square_period(ch);
      }
      self.sq_timer[ch] -= 1;
      if self.sq_timer[ch] == 0 {
        self.sq_step[ch] = (self.sq_step[ch] + 1) & 7;
        self.sq_timer[ch] = self.square_period(ch);
      }
    }
  }

  /// Advance the noise LFSR by one T-cycle (master-clock domain).
  fn step_noise(&mut self) {
    if !self.chan_on[3] {
      return;
    }
    let nr43 = self.regs[Self::idx(0xFF22)];
    // NR43's clock-divider field is the one place in the APU where a
    // zero field value is not a zero/disabled period: Pan Docs NR43
    // says "divider = 0 is treated as divider = 0.5 instead", i.e. twice
    // as fast as 1, which is 8 master clocks rather than 16 (compare the
    // envelope and sweep timers, which treat a zero period as 8 to mean
    // "no automatic update").
    let base = match nr43 & 0x07 {
      0 => 8u32,
      d => u32::from(d) << 4,
    };
    let period = base << (nr43 >> 4);
    // `period` is in master clocks and `tick` advances one master clock
    // per call, so the accumulator steps by 1 (cf. the square channels).
    self.noise_m_acc += 1;
    while self.noise_m_acc >= period {
      self.noise_m_acc -= period;
      let bit = (self.lfsr & 1) ^ ((self.lfsr >> 1) & 1);
      self.lfsr = (self.lfsr >> 1) | (bit << 14);
      if nr43 & 0x08 != 0 {
        // 7-bit mode: feedback also lands in bit 6.
        self.lfsr = (self.lfsr & !(1 << 6)) | (bit << 6);
      }
    }
  }

  /// Current 4-bit DAC value (0-15) for a channel. Silent when off.
  fn dac(&self, ch: usize) -> u32 {
    if !self.chan_on[ch] {
      return 0;
    }
    match ch {
      0 | 1 => {
        let nrx1 = if ch == 0 { 0xFF11 } else { 0xFF16 };
        let duty = usize::from((self.regs[Self::idx(nrx1)] >> 6) & 3);
        let high = u32::from((Self::DUTY[duty] >> self.sq_step[ch]) & 1);
        high * u32::from(self.env_vol[ch])
      }
      2 => {
        // NR32 volume code: 0 = mute, 1 = full, 2 = half, 3 = quarter.
        let shift = match (self.regs[Self::idx(0xFF1C)] >> 5) & 3 {
          0 => return 0,
          1 => 0,
          2 => 1,
          _ => 2,
        };
        u32::from(self.wave_buf >> shift)
      }
      // CH4 is inverted with respect to CH1/CH2, where a duty step of 1
      // emits the volume: here bit 0 of the LFSR selects between silence
      // and the envelope volume, so the DAC value is 0 when the bit is 1
      // and the volume when it is 0 (Pan Docs "Audio Details" "Noise
      // channel (CH4)": the LFSR is shifted right and "bit 0 selects
      // between 0 and the chosen volume").
      _ => u32::from(self.lfsr & 1 == 0) * u32::from(self.env_vol[3]),
    }
  }

  /// CGB PCM readback ($FF76/$FF77): the raw 4-bit digital outputs of the
  /// generation circuits. PCM12 packs ch1 (low nibble) and ch2 (high
  /// nibble); PCM34 packs ch3 and ch4. Read-only — the bus serves these
  /// in CGB mode so tests can observe the APU's internal state.
  pub(crate) fn pcm(&self, address: u16) -> u8 {
    let nibble = |ch: usize| (self.dac(ch) & 0x0F) as u8;
    if address == 0xFF76 {
      nibble(0) | (nibble(1) << 4)
    } else {
      nibble(2) | (nibble(3) << 4)
    }
  }

  /// Mix one T-cycle into the resampler: NR51 routes each channel to
  /// left/right, NR50 scales each side 0-7. Each side is emitted
  /// discretely (stereo, no downmix), normalized so per-side full-scale
  /// (4ch x 15 x 7 = 420) maps to i16 full-scale.
  ///
  /// Pan Docs "Audio Registers" $FF25 (NR51) splits the two outputs into
  /// nibbles: bits 3-0 route CH4, CH3, CH2, CH1 to RIGHT (SO1), and bits
  /// 7-4 route CH1, CH2, CH3, CH4 to LEFT (SO2). So the low nibble feeds
  /// `right` and the high nibble `left`, which is why the two nibble
  /// checks below look mirrored with respect to the channel index.
  fn mix_one(&mut self) {
    let nr50 = self.regs[Self::idx(0xFF24)];
    let nr51 = self.regs[Self::idx(0xFF25)];
    let mut left = 0u32;
    let mut right = 0u32;
    for ch in 0..4 {
      let d = self.dac(ch);
      if nr51 & (1 << ch) != 0 {
        right += d;
      }
      if nr51 & (1 << (ch + 4)) != 0 {
        left += d;
      }
    }
    // Pan Docs "Audio Registers" $FF24 (NR51): a value of 0 is treated as
    // volume 1 (very quiet), never mute; 7 is volume 8 (max). The +1 below
    // maps bits 0-7 → multipliers 1-8 instead of 0-7, so NR50=0 is quiet
    // but not silent, matching hardware.
    self.mix_sum_l += left * u32::from(((nr50 >> 4) & 7) + 1);
    self.mix_sum_r += right * u32::from((nr50 & 7) + 1);
    self.mix_count += 1;
    self.res_acc += 44_100;
    while self.res_acc >= 4_194_304 {
      self.res_acc -= 4_194_304;
      let n = self.mix_count.max(1);
      let avg_l = self.mix_sum_l / n;
      let avg_r = self.mix_sum_r / n;
      self.mix_sum_l = 0;
      self.mix_sum_r = 0;
      self.mix_count = 0;
      // Each `avg` cannot exceed 480 = 4ch × 15 × 8, so this always fits; saturate anyway.
      let l = i16::try_from(avg_l * 32_767 / 480).unwrap_or(i16::MAX);
      let r = i16::try_from(avg_r * 32_767 / 480).unwrap_or(i16::MAX);
      self.samples.push(l);
      self.samples.push(r);
    }
    // Bound stalled-consumer growth; drop oldest whole frames first.
    // `MAX_PENDING_SAMPLES` is even and pushes/consumes stay paired,
    // so draining exactly the excess preserves frame alignment.
    if self.samples.len() > MAX_PENDING_SAMPLES {
      let excess = self.samples.len() - MAX_PENDING_SAMPLES;
      self.samples.drain(..excess);
    }
  }

  /// Run oscillators and mixer for `cycles` T-cycles. Gated on power:
  /// unpowered output is silence and accumulates nothing.
  /// Oscillators + mixer, one mixer step per T-cycle. The channels only
  /// advance while powered, but the mixer always does: the DAC keeps
  /// emitting samples at 44.1 kHz while off (as silence), and hosts
  /// pace emulation off that sample rate. Starving it would make the
  /// emulator's speed a function of how fast the host drains its queue
  /// instead of real time.
  fn run_synth(&mut self, cycles: u32) {
    for _ in 0..cycles {
      if self.power {
        self.step_squares();
        self.step_noise();
      }
      self.mix_one();
    }
  }

  /// Drain mixed stereo frames (44.1 kHz `i16`, L,R interleaved)
  /// accumulated since the last call. Frontends call this once per frame
  /// (~735 frames).
  pub fn take_samples(&mut self) -> Vec<i16> {
    std::mem::take(&mut self.samples)
  }

  /// Borrow pending stereo frames (L,R interleaved) without draining.
  /// Hosts that copy on their own schedule (e.g. a browser worklet feed)
  /// read from here and release with [`APU::consume_samples`]: one host
  /// copy, zero core-side allocation after warmup.
  pub fn audio_buffer(&self) -> &[i16] {
    &self.samples
  }

  /// Drop the first `frames` pending stereo frames (saturates at the
  /// buffered amount). Pairs with [`APU::audio_buffer`].
  pub fn consume_samples(&mut self, frames: usize) {
    let n = frames.saturating_mul(2).min(self.samples.len());
    self.samples.drain(..n);
  }

  // ============================================================
  // Timing
  // ============================================================

  /// Advance the APU by `cycles` T-cycles.
  pub fn tick(&mut self, cycles: TCycles) {
    let cycles = cycles.0;
    self.t_cycles += u64::from(cycles);

    // ---- Wave timer (master-clock domain) ----
    // The frame sequencer (DIV-APU) keeps running regardless of power,
    // but wave playback only advances while powered with CH3 active.
    if self.power && self.chan_on[2] {
      let end = self.master_now();
      while self.wave_next <= end {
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
    while self.frame_cycles >= FRAME_STEP_CYCLES {
      self.frame_cycles -= FRAME_STEP_CYCLES;
      if self.power {
        let step = self.frame_step;
        self.clock_frame_step(step);
      }
      self.frame_step = (self.frame_step + 1) & 7;
    }

    // Oscillators + mixer run on the same T-cycles.
    self.run_synth(cycles);
  }

  /// Read the next wave nibble into the sample buffer.
  fn step_wave(&mut self) {
    // First sample after trigger is index 1 (lower nibble of byte 0).
    self.wave_pos = (self.wave_pos + 1) & 31;
    let b = self.regs[0x20 + (self.wave_pos / 2) as usize];
    let nibble = if self.wave_pos & 1 == 0 {
      b >> 4
    } else {
      b & 0x0F
    };
    self.wave_buf = nibble;
  }

  /// Clock length counters, sweep, and envelopes for one frame step.
  fn clock_frame_step(&mut self, step: u8) {
    // Length counters tick on even steps (256 Hz).
    if step & 1 == 0 {
      for ch in 0..4 {
        if self.len_enabled[ch] && self.len[ch] > 0 {
          self.len[ch] -= 1;
          if self.len[ch] == 0 {
            self.chan_on[ch] = false;
          }
        }
      }
    }
    // Sweep ticks on steps 2 and 6 (128 Hz, every 32768 T-cycles).
    if (step == 2 || step == 6) && self.sweep_enabled {
      if self.sweep_timer > 0 {
        self.sweep_timer -= 1;
      }
      if self.sweep_timer == 0 {
        let pace = self.sweep_pace();
        let shift = self.sweep_shift();
        // The timer reloads from the pace (a zero pace counts as 8), but
        // a calculation only runs with a nonzero pace. Same 0-as-8 rule
        // as the load in trigger_sweep (Pan Docs "Audio Details" "Obscure
        // Behavior": "the volume envelope and sweep timers treat a period
        // of 0 as 8"); keep the two in agreement.
        self.sweep_timer = if pace == 0 { 8 } else { pace };
        if pace != 0 && self.chan_on[0] {
          // A new frequency is always calculated and overflow-checked;
          // it is written back only when the step is nonzero.
          let next = self.sweep_calc();
          if next > 0x7FF {
            self.chan_on[0] = false;
          } else if shift != 0 {
            self.sweep_shadow = next;
            self.set_freq(next);
            // Second calculation + overflow check (not written back).
            if self.sweep_calc() > 0x7FF {
              self.chan_on[0] = false;
            }
          }
        }
      }
    }
    // Envelopes tick on step 7 (64 Hz).
    if step == 7 {
      for ch in [0usize, 1, 3] {
        if !self.chan_on[ch] {
          continue;
        }
        let nrx2 = match ch {
          0 => self.regs[Self::idx(0xFF12)],
          1 => self.regs[Self::idx(0xFF17)],
          _ => self.regs[Self::idx(0xFF21)],
        };
        let period = nrx2 & 0x07;
        if period == 0 {
          continue;
        }
        if self.env_timer[ch] > 0 {
          self.env_timer[ch] -= 1;
        }
        if self.env_timer[ch] == 0 {
          self.env_timer[ch] = period;
          if nrx2 & 0x08 != 0 {
            if self.env_vol[ch] < 15 {
              self.env_vol[ch] += 1;
            }
          } else if self.env_vol[ch] > 0 {
            self.env_vol[ch] -= 1;
          }
        }
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::bus::Bus;
  use crate::cartridge::Cartridge;
  use crate::joypad::Joypad;
  use crate::mem::Memory;
  use crate::serial::Serial;
  use crate::timer::Timer;

  fn test_cartridge() -> Cartridge<'static> {
    let mut rom = vec![0u8; 64 * 1024];
    rom[0x0147] = 0x00;
    rom[0x0148] = 0x01;
    rom[0x0149] = 0x00;
    let mut checksum: u8 = 0;
    for &b in &rom[0x0134..=0x014C] {
      checksum = checksum.wrapping_sub(b).wrapping_sub(1);
    }
    rom[0x014D] = checksum;
    let static_rom: &'static [u8] = Box::leak(rom.into_boxed_slice());
    Cartridge::try_new(static_rom).expect("valid test ROM")
  }

  /// Owned devices for a bus-level test.
  struct Harness {
    cartridge: Cartridge<'static>,
    apu: APU,
    timer: Timer,
    serial: Serial,
    joypad: Joypad,
    mem: Memory,
  }

  fn harness() -> Harness {
    Harness {
      cartridge: test_cartridge(),
      apu: APU::new(APUOptions::DMG),
      timer: Timer::new(),
      serial: Serial::new(),
      joypad: Joypad::new(),
      mem: Memory::new(),
    }
  }

  impl Harness {
    fn bus(&mut self) -> Bus<'_> {
      Bus {
        joypad: &mut self.joypad,
        apu: &mut self.apu,
        timer: &mut self.timer,
        serial: &mut self.serial,
        cartridge: &mut self.cartridge,
        mem: &mut self.mem,
      }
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
  /// Ticks in small chunks so the timing model and synthesis co-evolve,
  /// exactly as the per-instruction engine ticks do.
  fn square_440(bus: &mut Bus) -> Vec<i16> {
    bus.write(0xFF16, 0x80); // 50% duty
    bus.write(0xFF17, 0xF0); // vol 15, constant
    bus.write(0xFF18, 0xD6); // freq lo (1750 = 0x6D6)
    bus.write(0xFF19, 0x86); // trigger, freq hi
    for _ in 0..1024 {
      bus.apu.tick(TCycles(4096));
    }
    bus.apu.take_samples()
  }

  /// Tick ~0.1 s in instruction-sized chunks.
  fn tick_tenth(bus: &mut Bus) {
    for _ in 0..103 {
      bus.apu.tick(TCycles(4096));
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
    let mut apu = APU::new(APUOptions::DMG);
    let mut timer = Timer::new();
    let mut serial = Serial::new();
    let mut joypad = Joypad::new();
    let mut mem = Memory::new();
    let mut bus = Bus {
      joypad: &mut joypad,
      apu: &mut apu,
      timer: &mut timer,
      serial: &mut serial,
      cartridge: &mut cartridge,
      mem: &mut mem,
    };
    // shell init: sound off then on
    bus.write(0xFF26, 0);
    bus.write(0xFF26, 0x80);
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
        bus.apu.tick(TCycles(48));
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
    for _ in 0..16 {
      bus.apu.tick(TCycles(4096));
    }
    let s = bus.apu.take_samples();
    assert!(!s.is_empty() && s.len() % 2 == 0);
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
    for _ in 0..16 {
      bus.apu.tick(TCycles(4096));
    }
    let frames = bus.apu.audio_buffer().len() / 2;
    assert!(frames > 0, "must have buffered frames");
    // Borrowed view matches an owned drain of the same prefix.
    let head: Vec<i16> = bus.apu.audio_buffer()[..4].to_vec();
    bus.apu.consume_samples(2);
    assert_eq!(bus.apu.audio_buffer().len() / 2, frames - 2);
    let rest = bus.apu.take_samples();
    assert_eq!(&rest[..2], &head[2..]);
    // Over-consume saturates instead of panicking.
    bus.apu.consume_samples(usize::MAX);
    assert!(bus.apu.audio_buffer().is_empty());
  }

  #[test]
  fn audio_pending_is_bounded_when_stalled() {
    let mut h = harness();
    let mut bus = h.bus();
    power(&mut bus);
    bus.apu.samples = vec![0x1234; MAX_PENDING_SAMPLES + 100];
    bus.apu.tick(TCycles(95)); // a few mixer steps enforce the cap
    let n = bus.apu.audio_buffer().len();
    assert!(
      n <= MAX_PENDING_SAMPLES && n % 2 == 0,
      "capped and frame-aligned, got {n}"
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
    for _ in 0..154 {
      bus.apu.tick(TCycles(4096)); // ~0.15 s in chunks
    }
    let samples = bus.apu.take_samples();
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
      bus.apu.take_samples()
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
    let samples = bus.apu.take_samples();
    let min = *samples.iter().min().unwrap();
    let max = *samples.iter().max().unwrap();
    assert!(
      max - min > 2000,
      "ramp must swing the output (got {min}..{max})"
    );
  }

  #[test]
  fn silence_when_unpowered_or_idle() {
    let mut h = harness();
    let mut bus = h.bus();
    bus.apu.tick(TCycles(1000));
    // Unpowered still emits samples: the DAC runs at 44.1 kHz whatever
    // the power flag, and hosts pace emulation off that rate. It just
    // carries silence rather than signal.
    let s = bus.apu.take_samples();
    // 1000 T-cycles at 4194304 Hz / 44100 Hz = ~10 stereo frames.
    assert_eq!(s.len(), 20, "still emitting while unpowered");
    assert!(s.iter().all(|v| *v == 0), "unpowered is silent");
    power(&mut bus);
    bus.apu.tick(TCycles(10_000));
    assert!(bus.apu.take_samples().iter().all(|s| *s == 0));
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
  pub(crate) fn snapshot(&self) -> crate::save_state::ApuSaveState {
    crate::save_state::ApuSaveState {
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

  /// Restore the APU from a snapshot.
  pub(crate) fn restore(&mut self, state: crate::save_state::ApuSaveState) {
    self.power = state.power;
    self.cgb = state.cgb;
    self.regs = crate::save_state::fixed(&state.regs);
    self.len = crate::save_state::fixed(&state.len);
    self.len_enabled = crate::save_state::fixed(&state.len_enabled);
    self.chan_on = crate::save_state::fixed(&state.chan_on);
    self.frame_step = state.frame_step;
    self.frame_cycles = state.frame_cycles;
    self.t_cycles = state.t_cycles;
    self.sweep_timer = state.sweep_timer;
    self.sweep_enabled = state.sweep_enabled;
    self.sweep_shadow = state.sweep_shadow;
    self.sweep_neg_used = state.sweep_neg_used;
    self.env_vol = crate::save_state::fixed(&state.env_vol);
    self.env_timer = crate::save_state::fixed(&state.env_timer);
    self.wave_pos = state.wave_pos;
    self.wave_next = state.wave_next;
    self.wave_last = state.wave_last;
    self.wave_fired = state.wave_fired;
    self.wave_buf = state.wave_buf;
    self.sq_step = crate::save_state::fixed(&state.sq_step);
    self.sq_timer = crate::save_state::fixed(&state.sq_timer);
    self.lfsr = state.lfsr;
    self.noise_m_acc = state.noise_m_acc;
    self.mix_sum_l = state.mix_sum_l;
    self.mix_sum_r = state.mix_sum_r;
    self.mix_count = state.mix_count;
    self.res_acc = state.res_acc;
    self.samples = state.samples;
  }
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
