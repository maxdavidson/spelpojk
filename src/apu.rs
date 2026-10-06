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

/// Length-counter capacities per channel (CH1, CH2, CH3, CH4).
const MAX_LEN: [u16; 4] = [64, 64, 256, 64];

/// T-cycles per DIV-APU frame-sequencer step (512 Hz).
const FRAME_STEP_CYCLES: u32 = 8192;

pub(crate) struct APU {
  /// NR52 bit 7: APU powered.
  power: bool,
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
}

impl APU {
  pub fn new() -> Self {
    Self {
      power: false,
      regs: [0u8; 0x30],
      len: [u16::from(0u8); 4],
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
    }
  }

  // ============================================================
  // Register access
  // ============================================================

  fn idx(addr: u16) -> usize {
    (addr - 0xFF10) as usize
  }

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

  /// Master-clock time now (1 T-cycle = 4 master clocks).
  fn master_now(&self) -> u64 {
    self.t_cycles * 4
  }

  /// Wave sample period in master clocks: `8 * (2048 - freq)`.
  fn wave_period_m(&self) -> u64 {
    let f = self.wave_freq();
    8 * u64::from(2048 - f.min(2047))
  }

  /// Wave RAM is accessible only in a short window after each sample
  /// read (4 master clocks on a DMG). Outside it, reads return $FF and
  /// writes are ignored; inside it, the access hits the byte CH3 most
  /// recently read, regardless of the addressed byte.
  fn wave_readable(&self) -> bool {
    self.chan_on[2]
      && self.wave_fired
      && self.master_now().wrapping_sub(self.wave_last) < 4
  }

  pub fn read(&self, addr: u16) -> u8 {
    debug_assert!(matches!(addr, 0xFF10..=0xFF3F), "APU read out of range: {addr:#06X}");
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
          if self.wave_readable() {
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
    debug_assert!(matches!(addr, 0xFF10..=0xFF3F), "APU write out of range: {addr:#06X}");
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
        }
      }
      0xFF10..=0xFF25 => {
        if !self.power {
          // While powered off, writes are ignored — except the length
          // registers (NR11/NR21/NR31/NR41), which stay writable on a DMG
          // (Blargg tests 08 and 11). They update the live counters only;
          // the stored bytes read back clear until powered on.
          match addr {
            0xFF11 => self.len[0] = 64 - u16::from(value & 0x3F),
            0xFF16 => self.len[1] = 64 - u16::from(value & 0x3F),
            0xFF1B => self.len[2] = 256 - u16::from(value),
            0xFF20 => self.len[3] = 64 - u16::from(value & 0x3F),
            _ => {}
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
          // subtraction calculation ran disables CH1 immediately.
          0xFF10 => {
            let old = self.regs[Self::idx(addr)];
            self.regs[Self::idx(addr)] = value;
            if old & 0x08 != 0 && value & 0x08 == 0 && self.sweep_neg_used {
              self.chan_on[0] = false;
            }
            return;
          }
          // Length registers reload the live counter at once.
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
        // active, a write only lands (on the byte CH3 most recently read,
        // regardless of address) inside the readable window; otherwise it
        // is ignored.
        if self.chan_on[2] {
          if self.wave_readable() {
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
        // Envelope restarts from the NRx2 settings.
        let nrx2 = match ch {
          0 => self.regs[Self::idx(0xFF12)],
          1 => self.regs[Self::idx(0xFF17)],
          _ => self.regs[Self::idx(0xFF21)],
        };
        self.env_vol[ch] = nrx2 >> 4;
        let mut period = nrx2 & 0x07;
        if period == 0 {
          period = 8;
        }
        // Triggering as the envelope is about to be clocked reloads the
        // timer one higher (hardware quirk).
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
        // Retriggering while active corrupts the first wave-RAM bytes
        // (DMG quirk), but only when the retrigger lands exactly one APU
        // cycle (8 master clocks) before a scheduled sample read. The
        // corrupted bytes come from the 4-byte group holding sample
        // `(index + 1) >> 1` of the most recently read index.
        //
        // In grid terms the write micro-op offset cancels out, leaving a
        // boundary-exact rule: corrupt iff the next scheduled read is
        // exactly 8 master clocks out.
        if self.chan_on[2]
          && self.wave_next.wrapping_sub(self.master_now()) == 8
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
        self.wave_buf = 0;
        // The first sample is read one period plus a small hardware
        // delay after the trigger.
        self.wave_next = self.master_now() + 24 + self.wave_period_m().max(8);
        self.wave_last = self.wave_next;
      }
    }
  }

  /// CH1 sweep state reset on trigger, with the immediate
  /// frequency-calculation / overflow check.
  fn trigger_sweep(&mut self) {
    let nr10 = self.regs[Self::idx(0xFF10)];
    let pace = (nr10 >> 4) & 0x07;
    let shift = nr10 & 0x07;
    self.sweep_shadow = self.freq();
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
    let nr10 = self.regs[Self::idx(0xFF10)];
    let shift = nr10 & 0x07;
    let delta = self.sweep_shadow >> shift;
    
    if nr10 & 0x08 != 0 {
      self.sweep_neg_used = true;
      self.sweep_shadow.wrapping_sub(delta)
    } else {
      self.sweep_shadow.wrapping_add(delta)
    }
  }

  /// Write a freshly swept frequency back to NR13/NR14 (low 11 bits).
  fn set_freq(&mut self, freq: u16) {
    self.regs[Self::idx(0xFF13)] = (freq & 0xFF) as u8;
    let hi = self.regs[Self::idx(0xFF14)] & !0x07;
    self.regs[Self::idx(0xFF14)] = hi | ((freq >> 8) as u8 & 0x07);
  }

  // ============================================================
  // Timing
  // ============================================================

  /// Advance the APU by `cycles` T-cycles.
  pub fn tick(&mut self, cycles: u32) {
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
        self.wave_next = at + self.wave_period_m().max(8);
      }
    }

    // ---- Frame sequencer ----
    if !self.power {
      // DIV-APU keeps running while powered off, but nothing is clocked.
      // Still advance the step so phase keeps flowing like hardware.
      self.frame_cycles += cycles;
      while self.frame_cycles >= FRAME_STEP_CYCLES {
        self.frame_cycles -= FRAME_STEP_CYCLES;
        self.frame_step = (self.frame_step + 1) & 7;
      }
      return;
    }
    self.frame_cycles += cycles;
    while self.frame_cycles >= FRAME_STEP_CYCLES {
      self.frame_cycles -= FRAME_STEP_CYCLES;
      let step = self.frame_step;
      self.frame_step = (self.frame_step + 1) & 7;
      self.clock_frame_step(step);
    }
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
        let nr10 = self.regs[Self::idx(0xFF10)];
        let pace = (nr10 >> 4) & 0x07;
        let shift = nr10 & 0x07;
        // The timer reloads from the pace (a zero pace counts as 8),
        // but a calculation only runs with a nonzero pace.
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
  use crate::joypad::Joypad;
  use crate::cartridge::Cartridge;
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

  /// Mirrors Blargg `dmg_sound` test 2 (`01-registers`): every APU
  /// register loops through all 256 values and must read back the
  /// written value `ORed` with its fixed mask.
  #[test]
  fn apu_register_readback_masks() {
    let mut cartridge = test_cartridge();
    let mut apu = APU::new();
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
    for d in 0..=255u16 {
      let d = d as u8;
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
        bus.apu.tick(48);
      }
    }
  }
}
