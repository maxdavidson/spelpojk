use super::APU;

impl APU {
  /// Clock length counters, sweep, and envelopes for one frame step.
  pub(super) fn clock_frame_step(&mut self, step: u8) {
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
