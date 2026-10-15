use super::Mapper;
use crate::cartridge::{FrozenClock, RealTimeClock};
use crate::engine::SaveStateError;

/// RTC register indices: seconds, minutes, hours, day-low, day-high.
const RTC_SIZE: usize = 5;

/// Day-high register bits (Pan Docs): bit 0 = day counter high,
/// bit 6 = halt (1 = stop timer), bit 7 = day carry.
const RTC_DH_DAY_HIGH: u8 = 0x01;
const RTC_DH_HALT: u8 = 0x40;
const RTC_DH_CARRY: u8 = 0x80;
/// Writable day-high bits. The carry bit is writable too: it stays set until
/// software writes it back as 0 (Pan Docs "RTC Registers").
const RTC_DH_WRITABLE: u8 = RTC_DH_DAY_HIGH | RTC_DH_HALT | RTC_DH_CARRY;

/// RAM bank size: 8 KiB.
const RAM_BANK_LEN: usize = 0x2000;

pub struct Mbc3 {
  rom_bank: u8,
  ram_bank: u8,
  /// Selected RTC register (0x08-0x0C) when `Some`; otherwise the RAM
  /// bank above is selected.
  rtc_select: Option<u8>,
  ram_enabled: bool,
  /// Live RTC registers; advanced from the wall clock on latch.
  rtc: [u8; RTC_SIZE],
  /// Latched snapshot; reads return these.
  rtc_latched: [u8; RTC_SIZE],
  /// Latch sequence state: set by writing 0x00 to 0x6000-0x7FFF.
  latch_armed: bool,
  /// Wall-clock time the live registers were last brought up to date,
  /// in `clock` seconds. `None` until the first latch or RTC write.
  rtc_base_secs: Option<u32>,
  /// Time source for RTC ticking. Frozen by default, so tests are
  /// deterministic; frontends inject a real clock through `Engine::set_clock`.
  clock: Box<dyn RealTimeClock>,
}

impl Default for Mbc3 {
  fn default() -> Self {
    Self {
      rom_bank: 1,
      ram_bank: 0,
      rtc_select: None,
      ram_enabled: false,
      rtc: [0u8; RTC_SIZE],
      rtc_latched: [0u8; RTC_SIZE],
      latch_armed: false,
      rtc_base_secs: None,
      clock: Box::new(FrozenClock),
    }
  }
}

/// One RTC register from a battery footer, clamped to the range the timer
/// keeps: seconds and minutes below 60, hours below 24, and only the
/// day-high bits that exist. A corrupt footer then cannot put the clock
/// out of range.
fn sanitize_rtc(index: usize, raw: u32) -> u8 {
  let v = u8::try_from(raw).unwrap_or(0);
  match index {
    0 | 1 => v % 60,
    2 => v % 24,
    3 => v,
    _ => v & (RTC_DH_DAY_HIGH | RTC_DH_HALT | RTC_DH_CARRY),
  }
}

impl Mbc3 {
  /// ROM bank with the bank-0 quirk (0 behaves as 1).
  fn bank(&self) -> u32 {
    let bank = u32::from(self.rom_bank & 0x7F);
    if bank == 0 { 1 } else { bank }
  }

  /// Bring the live RTC registers up to the current wall-clock time.
  /// Halted timers do not advance. A timer with no base yet (never
  /// latched or written since construction) starts at now instead of
  /// refusing forever: hardware runs from power-on, and the first
  /// contact is the earliest observable point — otherwise a timer
  /// that is only ever latched would never start.
  fn tick_rtc(&mut self) {
    if self.rtc[4] & RTC_DH_HALT != 0 {
      return;
    }
    let now = self.clock.current_seconds();
    let base = *self.rtc_base_secs.get_or_insert(now);
    // A host clock that ran backwards rebases to now. Otherwise the base
    // stays ahead of the clock and the timer freezes until it catches up.
    if now < base {
      self.rtc_base_secs = Some(now);
      return;
    }
    let elapsed = u64::from(now - base);
    if elapsed == 0 {
      return;
    }
    self.rtc_base_secs = Some(now);
    let mut carry = elapsed;
    for (i, modulus) in [(0, 60), (1, 60), (2, 24)] {
      let total = u64::from(self.rtc[i]) + carry;
      // Remainder always fits: remainders are below `modulus` (<= 60).
      self.rtc[i] = u8::try_from(total % modulus).unwrap_or(0xFF);
      carry = total / modulus;
    }
    let mut day =
      u64::from(self.rtc[3]) | (u64::from(self.rtc[4] & RTC_DH_DAY_HIGH) << 8);
    day += carry;
    if day > 0x1FF {
      self.rtc[4] |= RTC_DH_CARRY;
    }
    // Modulo 512: multi-wrap collapses, which is fine — latches land
    // seconds apart in practice, and both remainders fit a byte.
    let day = day % 0x200;
    self.rtc[3] = u8::try_from(day & 0xFF).unwrap_or(0xFF);
    let high = self.rtc[4] & (RTC_DH_HALT | RTC_DH_CARRY);
    self.rtc[4] = high | u8::try_from((day >> 8) & 1).unwrap_or(0);
  }

  /// RAM byte index, or `None` when RAM/RTC access is disabled. The bank
  /// is masked to the banks this cartridge has, so a cart with less RAM
  /// mirrors its banks.
  fn ram_index(&self, offset: u16, ram_len: usize) -> Option<usize> {
    if !self.ram_enabled || self.rtc_select.is_some() {
      return None;
    }
    let banks = u32::try_from((ram_len / RAM_BANK_LEN).max(1))
      .unwrap_or(1)
      .next_power_of_two();
    let bank = u32::from(self.ram_bank) & (banks - 1);
    Some(((bank << 13) | u32::from(offset & 0x1FFF)) as usize)
  }
}

impl Mapper for Mbc3 {
  fn read_rom(&self, rom: &[u8], offset: u16) -> u8 {
    let addr = u32::from(offset);
    let index = if addr < 0x4000 {
      addr
    } else {
      (self.bank() << 14) + (addr - 0x4000)
    };
    // Unconnected ROM address lines mirror a bank past the end of the image.
    match rom.len() {
      0 => 0xFF,
      len => rom[index as usize % len],
    }
  }

  fn read_ram(&self, ram: &[u8], offset: u16) -> u8 {
    if !self.ram_enabled {
      return 0xFF;
    }
    if let Some(reg) = self.rtc_select {
      return self.rtc_latched[(reg - 0x08) as usize];
    }
    match self.ram_index(offset, ram.len()) {
      Some(i) => ram.get(i).copied().unwrap_or(0xFF),
      None => 0xFF,
    }
  }

  fn write_rom(&mut self, offset: u16, value: u8) {
    let off = offset as usize;
    match off {
      // RAM + RTC enable: low nibble 0xA enables, else disables.
      0x0000..=0x1FFF => {
        self.ram_enabled = value & 0x0F == 0x0A;
      }
      // ROM bank number, low 7 bits (0 behaves as 1).
      0x2000..=0x3FFF => {
        let bank = value & 0x7F;
        self.rom_bank = if bank == 0 { 1 } else { bank };
      }
      // RAM bank (0-3) or RTC register select (0x08-0x0C).
      0x4000..=0x5FFF => {
        if value <= 0x03 {
          self.ram_bank = value;
          self.rtc_select = None;
        } else if (0x08..=0x0C).contains(&value) {
          self.rtc_select = Some(value);
        }
        // Other values: keep the previous selection.
      }
      // Latch clock data: 0x00 arms, 0x01 snapshots live -> latched.
      0x6000..=0x7FFF => {
        if value == 0x00 {
          self.latch_armed = true;
        } else if value == 0x01 && self.latch_armed {
          self.tick_rtc();
          self.rtc_latched = self.rtc;
          self.latch_armed = false;
        } else {
          self.latch_armed = false;
        }
      }
      _ => {}
    }
  }

  fn write_ram(&mut self, ram: &mut [u8], offset: u16, value: u8) {
    if !self.ram_enabled {
      return;
    }
    if let Some(reg) = self.rtc_select {
      // Bring the registers up to date first: time that passed before this
      // write belongs to the old values, and the rebase below would drop it.
      self.tick_rtc();
      // Writes land in the live registers (day-high: only day-high
      // and halt bits are writable). Rebase the wall clock so the
      // next tick advances from the written time.
      let i = (reg - 0x08) as usize;
      self.rtc[i] = match reg {
        // Seconds and minutes are 6 bits, hours 5 bits; day low is all 8.
        0x08 | 0x09 => value & 0x3F,
        0x0A => value & 0x1F,
        0x0B => value,
        _ => value & RTC_DH_WRITABLE,
      };
      self.rtc_base_secs = Some(self.clock.current_seconds());
      return;
    }
    if let Some(i) = self.ram_index(offset, ram.len())
      && let Some(slot) = ram.get_mut(i)
    {
      *slot = value;
    }
  }

  fn debug_state(&self, _rom: &[u8]) -> super::MapperState {
    super::MapperState {
      rom_bank: self.bank(),
      ram_bank: if self.rtc_select.is_some() {
        None
      } else {
        Some(self.ram_bank)
      },
      ram_enabled: self.ram_enabled,
    }
  }

  fn set_clock(&mut self, clock: Box<dyn RealTimeClock>) {
    self.clock = clock;
    // Rebase so the next tick advances from the new source's now.
    self.rtc_base_secs = Some(self.clock.current_seconds());
  }

  fn save_state(&self) -> super::MapperSaveState {
    super::MapperSaveState::Mbc3(super::Mbc3SaveState {
      rom_bank: self.rom_bank,
      ram_bank: self.ram_bank,
      ram_enabled: self.ram_enabled,
      rtc: self.rtc,
      rtc_latched: self.rtc_latched,
      latch_armed: self.latch_armed,
      rtc_base_secs: self.rtc_base_secs,
      rtc_select: self.rtc_select,
    })
  }

  fn rtc_footer(&self) -> Option<[u8; super::RTC_FOOTER_LEN]> {
    // The live registers are current as of `rtc_base_secs`, so that is the
    // timestamp: a load adds the time that passed since then.
    let stamp = self
      .rtc_base_secs
      .unwrap_or_else(|| self.clock.current_seconds());
    let mut out = [0u8; super::RTC_FOOTER_LEN];
    for (i, reg) in self.rtc.iter().chain(self.rtc_latched.iter()).enumerate() {
      out[i * 4..i * 4 + 4].copy_from_slice(&u32::from(*reg).to_le_bytes());
    }
    out[40..48].copy_from_slice(&u64::from(stamp).to_le_bytes());
    Some(out)
  }

  fn load_rtc_footer(&mut self, footer: &[u8; super::RTC_FOOTER_LEN]) {
    let word = |i: usize| {
      let b = &footer[i * 4..i * 4 + 4];
      u32::from_le_bytes([b[0], b[1], b[2], b[3]])
    };
    for (i, (live, latched)) in self
      .rtc
      .iter_mut()
      .zip(self.rtc_latched.iter_mut())
      .enumerate()
    {
      *live = sanitize_rtc(i, word(i));
      *latched = sanitize_rtc(i, word(RTC_SIZE + i));
    }
    let stamp: [u8; 8] = footer[40..48].try_into().expect("8-byte stamp");
    // A stamp past u32 range (a corrupt or far-future file) is clamped; the
    // tick then sees the clock behind it and rebases.
    self.rtc_base_secs =
      Some(u32::try_from(u64::from_le_bytes(stamp)).unwrap_or(u32::MAX));
  }

  fn check_state(
    &self,
    state: &super::MapperSaveState,
  ) -> Result<(), SaveStateError> {
    // The RTC select indexes the latched registers as `reg - 0x08`, so
    // anything outside 0x08-0x0C would underflow or index out of bounds.
    if let super::MapperSaveState::Mbc3(s) = state
      && s
        .rtc_select
        .is_some_and(|reg| !(0x08..=0x0C).contains(&reg))
    {
      return Err(SaveStateError::Invalid {
        field: "mbc3.rtc_select",
      });
    }
    Ok(())
  }

  fn load_state(&mut self, state: &super::MapperSaveState) {
    if let super::MapperSaveState::Mbc3(s) = state {
      self.rom_bank = s.rom_bank;
      self.ram_bank = s.ram_bank;
      self.ram_enabled = s.ram_enabled;
      self.rtc = s.rtc;
      self.rtc_latched = s.rtc_latched;
      self.latch_armed = s.latch_armed;
      self.rtc_base_secs = s.rtc_base_secs;
      self.rtc_select = s.rtc_select;
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  // Deliberately wraps: position-dependent test pattern.
  #[allow(clippy::cast_possible_truncation)]
  fn test_rom() -> Vec<u8> {
    (0..0x10000u32)
      .map(|i| (i.wrapping_mul(7) >> 3) as u8)
      .collect()
  }

  /// Mapper with a frozen clock: wall time can never advance mid-test
  /// and flake the latch assertions.
  fn mbc() -> Mbc3 {
    let mut m = Mbc3::default();
    m.set_clock(Box::new(FrozenClock));
    m
  }

  #[test]
  fn check_state_rejects_an_rtc_select_outside_0x08_to_0x0c() {
    let m = mbc();
    let mut s = m.save_state();
    assert!(m.check_state(&s).is_ok());
    let super::super::MapperSaveState::Mbc3(inner) = &mut s else {
      panic!("MBC3 snapshot expected");
    };
    inner.rtc_select = Some(0x07);
    assert!(matches!(
      m.check_state(&s),
      Err(SaveStateError::Invalid {
        field: "mbc3.rtc_select"
      })
    ));
  }

  /// A clock the test moves by hand, to drive the RTC through host time.
  #[derive(Clone)]
  struct ManualClock(std::sync::Arc<std::sync::atomic::AtomicU32>);

  impl RealTimeClock for ManualClock {
    fn current_seconds(&self) -> u32 {
      self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
  }

  fn set_time(now: &std::sync::Arc<std::sync::atomic::AtomicU32>, secs: u32) {
    now.store(secs, std::sync::atomic::Ordering::SeqCst);
  }

  /// Latch the live RTC into the readable registers.
  fn latch(m: &mut Mbc3) {
    m.write_rom(0x6000, 0x00);
    m.write_rom(0x6000, 0x01);
  }

  #[test]
  fn rtc_write_keeps_the_time_already_elapsed() {
    let now = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(100));
    let mut m = Mbc3::default();
    m.set_clock(Box::new(ManualClock(now.clone())));
    let mut ram = vec![0u8; 0x2000];
    m.write_rom(0x0000, 0x0A); // enable RAM and the RTC
    m.write_rom(0x4000, 0x09); // minutes register
    m.write_ram(&mut ram, 0, 0); // starts the clock at t=100

    set_time(&now, 130); // 30 s pass
    m.write_ram(&mut ram, 0, 7); // minutes = 7; the 30 s must land in seconds
    latch(&mut m);
    m.write_rom(0x4000, 0x08); // seconds register
    assert_eq!(m.read_ram(&ram, 0), 30, "elapsed seconds were dropped");
  }

  #[test]
  fn rtc_keeps_running_after_the_host_clock_goes_backwards() {
    let now = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(1000));
    let mut m = Mbc3::default();
    m.set_clock(Box::new(ManualClock(now.clone())));
    let mut ram = vec![0u8; 0x2000];
    m.write_rom(0x0000, 0x0A);
    m.write_rom(0x4000, 0x08);
    m.write_ram(&mut ram, 0, 0); // base at t=1000

    set_time(&now, 500); // wall clock steps back
    latch(&mut m);
    set_time(&now, 510);
    latch(&mut m);
    assert_eq!(m.read_ram(&ram, 0), 10, "RTC froze after a backwards step");
  }

  #[test]
  fn rtc_footer_carries_elapsed_time_across_sessions() {
    let now = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(100));
    let mut first = Mbc3::default();
    first.set_clock(Box::new(ManualClock(now.clone())));
    let mut ram = vec![0u8; 0x2000];
    first.write_rom(0x0000, 0x0A);
    first.write_rom(0x4000, 0x08);
    first.write_ram(&mut ram, 0, 0); // base at t=100
    let footer = first.rtc_footer().expect("MBC3 has a clock");

    // Reopen 30 s later with the footer loaded: the gap must reach the clock.
    let later = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(130));
    let mut second = Mbc3::default();
    second.set_clock(Box::new(ManualClock(later)));
    second.load_rtc_footer(&footer);
    second.write_rom(0x0000, 0x0A);
    latch(&mut second);
    second.write_rom(0x4000, 0x08);
    assert_eq!(second.read_ram(&ram, 0), 30, "footer lost the elapsed time");
  }

  #[test]
  fn bank_switching_with_quirk() {
    let rom = test_rom();
    let mut m = mbc();
    // Power-on state selects bank 1 in the upper window.
    assert_eq!(m.read_rom(&rom, 0x4000), rom[0x4000]);
    m.write_rom(0x2000, 0x02);
    assert_eq!(m.read_rom(&rom, 0x4000), rom[0x8000]);
    // Bank 0 behaves as bank 1.
    m.write_rom(0x2000, 0x00);
    assert_eq!(m.read_rom(&rom, 0x4000), rom[0x4000]);
    // Only the low 7 bits count.
    m.write_rom(0x2000, 0x82);
    assert_eq!(m.read_rom(&rom, 0x4000), rom[0x8000]);
    // Lower window is always bank 0.
    assert_eq!(m.read_rom(&rom, 0x1234), rom[0x1234]);
  }

  #[test]
  fn ram_gated_by_enable() {
    let mut ram = vec![0u8; 0x2000];
    let mut m = mbc();
    assert_eq!(m.read_ram(&ram, 0x0000), 0xFF);
    m.write_ram(&mut ram, 0x0000, 0x42);
    assert_eq!(ram[0], 0);
    m.write_rom(0x0000, 0x0A);
    m.write_ram(&mut ram, 0x0000, 0x42);
    assert_eq!(m.read_ram(&ram, 0x0000), 0x42);
    m.write_rom(0x0000, 0x00);
    assert_eq!(m.read_ram(&ram, 0x0000), 0xFF);
  }

  #[test]
  fn rtc_latch_snapshot() {
    let mut ram = vec![0u8; 0x2000];
    let mut m = mbc();
    m.write_rom(0x0000, 0x0A); // enable
    // Select seconds register, write 0x2A to the live counter.
    m.write_rom(0x4000, 0x08);
    m.write_ram(&mut ram, 0x0000, 0x2A);
    // Not latched yet: reads return the old snapshot (0).
    assert_eq!(m.read_ram(&ram, 0x0000), 0x00);
    // Latch sequence 0x00 -> 0x01 snapshots live -> latched.
    m.write_rom(0x6000, 0x00);
    m.write_rom(0x6000, 0x01);
    assert_eq!(m.read_ram(&ram, 0x0000), 0x2A);
    // Live writes after the latch do not move the snapshot.
    m.write_ram(&mut ram, 0x0000, 0x10);
    assert_eq!(m.read_ram(&ram, 0x0000), 0x2A);
    m.write_rom(0x6000, 0x00);
    m.write_rom(0x6000, 0x01);
    assert_eq!(m.read_ram(&ram, 0x0000), 0x10);
  }

  #[test]
  fn rtc_select_and_ram_bank_coexist() {
    let mut ram = vec![0u8; 0x8000];
    let mut m = mbc();
    m.write_rom(0x0000, 0x0A);
    m.write_rom(0x4000, 0x02); // RAM bank 2
    m.write_ram(&mut ram, 0x0000, 0x77);
    assert_eq!(m.read_ram(&ram, 0x0000), 0x77);
    // Selecting an RTC register hides RAM; reselecting restores it.
    m.write_rom(0x4000, 0x0B);
    m.write_rom(0x6000, 0x00);
    m.write_rom(0x6000, 0x01);
    assert_eq!(m.read_ram(&ram, 0x0000), 0x00); // latched minutes
    m.write_rom(0x4000, 0x02);
    assert_eq!(m.read_ram(&ram, 0x0000), 0x77);
  }

  /// The carry bit is set by overflow and cleared by writing 0 to it.
  #[test]
  fn day_carry_can_be_cleared() {
    let mut ram = vec![0u8; 0x8000];
    let mut m = mbc();
    m.write_rom(0x0000, 0x0A);
    m.write_rom(0x4000, 0x0C); // day-high register
    m.write_ram(&mut ram, 0x0000, 0x80);
    latch(&mut m);
    assert_eq!(m.read_ram(&ram, 0x0000), 0x80);
    m.write_ram(&mut ram, 0x0000, 0x00);
    latch(&mut m);
    assert_eq!(m.read_ram(&ram, 0x0000), 0x00);
  }

  /// Seconds and minutes keep 6 bits, hours 5.
  #[test]
  fn rtc_registers_keep_their_width() {
    let mut ram = vec![0u8; 0x8000];
    let mut m = mbc();
    m.write_rom(0x0000, 0x0A);
    for (register, written, kept) in
      [(0x08u8, 0xFF, 0x3F), (0x09, 0xFF, 0x3F), (0x0A, 0xFF, 0x1F)]
    {
      m.write_rom(0x4000, register);
      m.write_ram(&mut ram, 0x0000, written);
      latch(&mut m);
      assert_eq!(m.read_ram(&ram, 0x0000), kept, "register {register:#04X}");
    }
  }

  /// Only the banks the cart has are reachable: an 8 KiB cart answers
  /// every RAM bank from its one bank.
  #[test]
  fn ram_banks_mirror_on_a_small_cart() {
    let mut ram = vec![0u8; 0x2000];
    let mut m = mbc();
    m.write_rom(0x0000, 0x0A);
    m.write_rom(0x4000, 0x03);
    m.write_ram(&mut ram, 0x0000, 0x5A);
    assert_eq!(ram[0], 0x5A);
    m.write_rom(0x4000, 0x00);
    assert_eq!(m.read_ram(&ram, 0x0000), 0x5A);
  }

  /// A ROM bank past the end of the image mirrors onto it.
  #[test]
  fn rom_bank_past_the_image_mirrors() {
    let rom = test_rom();
    let mut m = mbc();
    m.write_rom(0x2000, 0x05); // bank 5 of a 4-bank image: wraps to bank 1
    assert_eq!(m.read_rom(&rom, 0x4000), rom[0x4000]);
  }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Mbc3SaveState {
  rom_bank: u8,
  ram_bank: u8,
  ram_enabled: bool,
  rtc: [u8; 5],
  rtc_latched: [u8; 5],
  latch_armed: bool,
  rtc_base_secs: Option<u32>,
  rtc_select: Option<u8>,
}
