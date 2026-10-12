use super::{APU, MAX_PENDING_SAMPLES};

impl APU {
  /// Current 4-bit DAC value (0-15) for a channel. Silent when off.
  pub(super) fn dac(&self, ch: usize) -> u32 {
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
  pub(super) fn mix_one(&mut self) {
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
    // Bound stalled-consumer growth; drop oldest whole frames first. Trim to
    // half the cap, not to the cap: a trim to the cap would memmove the whole
    // buffer on every sample once full. Both the cap and its half are even and
    // pushes/consumes stay paired, so the trim keeps frame alignment.
    if self.samples.len() > MAX_PENDING_SAMPLES {
      let keep = MAX_PENDING_SAMPLES / 2;
      let excess = self.samples.len() - keep;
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
  pub(super) fn run_synth(&mut self, cycles: u32) {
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
}
