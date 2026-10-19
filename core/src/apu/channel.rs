use super::{APU, MAX_LEN};

impl APU {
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
  /// off — it does not touch `NRx2` (Pan Docs "Audio Details" "DACs").
  pub(super) fn dac_on(&self, ch: usize) -> bool {
    match ch {
      0 => self.regs[Self::idx(0xFF12)] & 0xF8 != 0,
      1 => self.regs[Self::idx(0xFF17)] & 0xF8 != 0,
      2 => self.regs[Self::idx(0xFF1A)] & 0x80 != 0,
      _ => self.regs[Self::idx(0xFF21)] & 0xF8 != 0,
    }
  }

  pub(super) fn freq(&self) -> u16 {
    // CH1 frequency (NR13 + NR14 low 3 bits); used by the sweep.
    u16::from(self.regs[Self::idx(0xFF13)])
      | (u16::from(self.regs[Self::idx(0xFF14)] & 0x07) << 8)
  }

  pub(super) fn wave_freq(&self) -> u16 {
    u16::from(self.regs[Self::idx(0xFF1D)])
      | (u16::from(self.regs[Self::idx(0xFF1E)] & 0x07) << 8)
  }

  /// Master-clock time now. [`Apu::tick`] receives [`TCycles`] where
  /// 1 T-cycle = 1 master clock (see `crate::time`), so this is just the
  /// accumulated tick count.
  pub(super) fn master_now(&self) -> u64 {
    self.t_cycles
  }

  /// Wave sample period in master clocks: `2 * (2048 - freq)`.
  ///
  /// The wave period divider is clocked at 2,097,152 Hz (half the 4.194304
  /// MHz master clock, i.e. 2 master clocks per divider tick). Each full
  /// period spans `2048 - freq` divider ticks, so in master clocks that is
  /// `2 * (2048 - freq)`. (Pan Docs FF1D: wave divider clocked at 2097152
  /// Hz; the sample rate is `2097152 / (2048 - period_value)`.)
  pub(super) fn wave_period_m(&self) -> u64 {
    let f = self.wave_freq();
    2 * u64::from(2048 - f.min(2047))
  }

  /// Wave RAM is accessible only in the same master clock as each
  /// sample read on a DMG (1 master clock). Outside it, reads return $FF
  /// and writes are ignored; inside it, the access hits the byte CH3
  /// most recently read, regardless of the addressed byte.
  pub(super) fn wave_readable(&self) -> bool {
    self.chan_on[2]
      && self.wave_fired
      && self.master_now().wrapping_sub(self.wave_last) < 1
  }

  /// Handle a write to a channel's `NRx4` (trigger / length enable),
  /// including the DMG length extra-clocking quirks.
  pub(super) fn write_nrx4(&mut self, ch: usize, value: u8) {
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
  pub(super) fn trigger(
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
        let was_on = self.chan_on[ch];
        self.chan_on[ch] = true;
        // The frequency timer reloads, but the duty position carries on:
        // only powering the APU off resets it (Gambatte sound
        // ch1_duty*_pattern_pos*). The noise LFSR goes to all-ones.
        if ch < 2 {
          // Starting a stopped channel delays its first step by 8 T more
          // (SameBoy's `delay`; fitted to Gambatte sound ch1_duty*).
          let start_delay = if was_on { 0 } else { 8 };
          self.sq_timer[ch] = self.square_period(ch) + start_delay;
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
  pub(super) fn trigger_sweep(&mut self) {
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
  pub(super) fn sweep_calc(&mut self) -> u16 {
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
  pub(super) fn sweep_pace(&self) -> u8 {
    (self.regs[Self::idx(0xFF10)] >> 4) & 0x07
  }

  pub(super) fn sweep_shift(&self) -> u8 {
    self.regs[Self::idx(0xFF10)] & 0x07
  }

  /// NR10 sweep direction: true = subtract.
  pub(super) fn sweep_neg(&self) -> bool {
    self.regs[Self::idx(0xFF10)] & 0x08 != 0
  }

  /// Write a freshly swept frequency back to NR13/NR14 (low 11 bits).
  pub(super) fn set_freq(&mut self, freq: u16) {
    let [lo, hi] = freq.to_le_bytes();
    self.regs[Self::idx(0xFF13)] = lo;
    let flags = self.regs[Self::idx(0xFF14)] & !0x07;
    self.regs[Self::idx(0xFF14)] = flags | (hi & 0x07);
  }

  /// CH1/CH2 frequency from NRx3/NRx4 (11 bits).
  pub(super) fn square_freq(&self, ch: usize) -> u16 {
    let (lo, hi) = if ch == 0 {
      (0xFF13, 0xFF14)
    } else {
      (0xFF18, 0xFF19)
    };
    u16::from(self.regs[Self::idx(lo)])
      | (u16::from(self.regs[Self::idx(hi)] & 0x07) << 8)
  }

  /// T-cycles per duty step: `(2048 - freq) * 4` (1 MHz timer).
  pub(super) fn square_period(&self, ch: usize) -> u32 {
    u32::from(2048 - self.square_freq(ch).min(2047)) * 4
  }

  /// Advance square duty positions by one T-cycle. Returns whether a square's
  /// DAC output changed: the DAC reads only the duty bit at the position, so
  /// a step onto a position with the same bit changes nothing.
  pub(super) fn step_squares(&mut self) -> bool {
    let mut stepped = false;
    for ch in 0..2 {
      if !self.chan_on[ch] {
        continue;
      }
      if self.sq_timer[ch] == 0 {
        self.sq_timer[ch] = self.square_period(ch);
      }
      self.sq_timer[ch] -= 1;
      if self.sq_timer[ch] == 0 {
        let was = self.duty_bit(ch, self.sq_step[ch]);
        self.sq_step[ch] = (self.sq_step[ch] + 1) & 7;
        self.sq_timer[ch] = self.square_period(ch);
        stepped |= self.duty_bit(ch, self.sq_step[ch]) != was;
      }
    }
    stepped
  }

  /// The duty bit the DAC reads for square `ch` at duty position `step`.
  fn duty_bit(&self, ch: usize, step: u8) -> bool {
    let nrx1 = if ch == 0 { 0xFF11 } else { 0xFF16 };
    let duty = usize::from((self.regs[Self::idx(nrx1)] >> 6) & 3);
    (Self::DUTY[duty] >> (7 - step)) & 1 == 1
  }

  /// Master clocks per noise LFSR shift, from NR43.
  pub(super) fn noise_period(&self) -> u32 {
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
    base << (nr43 >> 4)
  }

  /// Advance the noise LFSR by one T-cycle (master-clock domain). Returns
  /// whether bit 0 flipped, the only LFSR state the DAC reads.
  pub(super) fn step_noise(&mut self) -> bool {
    if !self.chan_on[3] {
      return false;
    }
    let period = self.noise_period();
    // `period` is in master clocks and `tick` advances one master clock
    // per call, so the accumulator steps by 1 (cf. the square channels).
    let low_before = self.lfsr & 1;
    self.noise_m_acc += 1;
    while self.noise_m_acc >= period {
      self.noise_m_acc -= period;
      self.lfsr = self.lfsr_shifted(self.lfsr);
    }
    self.lfsr & 1 != low_before
  }

  /// `lfsr` after one noise shift with the current NR43 width.
  pub(super) fn lfsr_shifted(&self, lfsr: u16) -> u16 {
    let bit = (lfsr & 1) ^ ((lfsr >> 1) & 1);
    let shifted = (lfsr >> 1) | (bit << 14);
    if self.regs[Self::idx(0xFF22)] & 0x08 != 0 {
      // 7-bit mode: feedback also lands in bit 6.
      (shifted & !(1 << 6)) | (bit << 6)
    } else {
      shifted
    }
  }

  /// T-cycles until the next square duty step or noise LFSR shift, counting
  /// that cycle as 1. `u32::MAX` when no timer runs. Matches the step
  /// functions: a zero countdown reloads before its first decrement.
  pub(super) fn cycles_to_timer_event(&self) -> u32 {
    let mut next = u32::MAX;
    for ch in 0..2 {
      if self.chan_on[ch] {
        next = next.min(self.sq_countdown(ch));
      }
    }
    if self.chan_on[3] {
      let period = self.noise_period();
      let to_shift = if self.noise_m_acc >= period {
        1
      } else {
        period - self.noise_m_acc
      };
      next = next.min(to_shift);
    }
    next
  }

  /// T-cycles until square `ch` steps, counting the cycle as 1.
  pub(super) fn sq_countdown(&self, ch: usize) -> u32 {
    if self.sq_timer[ch] == 0 {
      self.square_period(ch)
    } else {
      self.sq_timer[ch]
    }
  }

  /// Advance the square and noise timers by `cycles` T-cycles, leaving them
  /// where `cycles` single steps would. Only valid for `cycles` below
  /// [`APU::cycles_to_timer_event`], so no timer fires inside the span.
  pub(super) fn advance_timers(&mut self, cycles: u32) {
    for ch in 0..2 {
      if self.chan_on[ch] {
        self.sq_timer[ch] = self.sq_countdown(ch) - cycles;
      }
    }
    if self.chan_on[3] {
      self.noise_m_acc += cycles;
    }
  }

  /// Read the next wave nibble into the sample buffer.
  pub(super) fn step_wave(&mut self) {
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
}
