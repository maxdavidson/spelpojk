use crate::interrupts::Interrupts;

/// Game Boy joypad ($FF00): direction/button selection and active-low
/// status, plus the joypad interrupt (IF bit 4) on falling edges.
///
/// Selection is purely combinational: the host pushes button events with
/// [`Joypad::set_pressed`], and reads/writes evaluate the $FF00 matrix
/// on demand. No per-cycle ticking is needed.
pub(crate) struct Joypad {
  /// Currently pressed buttons, one bit per [`Button`] discriminant.
  pressed: u8,
  /// Select lines as written (bits 5-4; 0 = group selected).
  select: u8,
  /// Last presented status nibble (bits 3-0), for edge detection.
  last_output: u8,
}

/// Buttons in nibble order: directions 0-3, buttons 4-7.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Button {
  Right = 0,
  Left = 1,
  Up = 2,
  Down = 3,
  A = 4,
  B = 5,
  Select = 6,
  Start = 7,
}

impl Button {
  /// Bit index of this button in a held mask, as `Engine::set_button_mask`
  /// takes it. The single place where the discriminant becomes a shift amount.
  pub const fn bit(self) -> u8 {
    self as u8
  }
}

impl Joypad {
  pub fn new() -> Self {
    Self {
      pressed: 0,
      // Powers up with BOTH groups selected ($00 written, as the boot ROM
      // leaves it), so an untouched joypad reads $CF with nothing held. That
      // is the DMG post-boot value (Pan Docs "Power Up Sequence"); the CGB
      // value is not checked here.
      select: 0x00,
      last_output: 0x0F,
    }
  }

  /// Currently selected status nibble (active low). With both groups
  /// selected the nibbles mix (AND).
  /// Whether a selected button line is low: the STOP exit (SameBoy `stop()`).
  pub(crate) fn exits_stop(&self) -> bool {
    self.output() & 0x0F != 0x0F
  }

  fn output(&self) -> u8 {
    let mut nibble = 0x0F;
    if self.select & 0x10 == 0 {
      // Directions selected: Right/Left/Up/Down, active low.
      nibble &= (!self.pressed) & 0x0F;
    }
    if self.select & 0x20 == 0 {
      // Buttons selected: A/B/Select/Start, active low.
      nibble &= (!(self.pressed >> 4)) & 0x0F;
    }
    // Gekkio's MMIO findings pin the mixing, which Pan Docs
    // under-documents: with both groups selected the two nibbles are
    // ANDed into one, so writing $00 to P1 presents BOTH groups at once
    // (Right + A held reads $CE), not one or the other. Unselected
    // groups contribute all-1s — Pan Docs $FF00: "If neither buttons
    // nor d-pad is selected ($30 was written), then the low nibble
    // reads $F (all buttons released)."
    nibble
  }

  /// Recompute the output nibble, requesting the joypad interrupt on any
  /// high-to-low transition. Pan Docs "INT $60 — Joypad interrupt": the
  /// request is raised "when any of P1 bits 0-3 change from High to
  /// Low", so the edge has to be evaluated on every occasion the
  /// presented nibble can move — button changes *and* select writes.
  /// That means selecting a group while one of its buttons is held
  /// fires it too (`select_write_edge_requests_interrupt`), while
  /// re-pressing an already-held button does not, because that is a
  /// level and not an edge (`press_edge_requests_interrupt`).
  fn poll(&mut self, mem: &mut crate::memory::Memory) {
    let output = self.output();
    if (self.last_output & !output) != 0 {
      mem.request_interrupt(Interrupts::JOYPAD);
    }
    self.last_output = output;
  }

  pub fn read(&self, _address: u16) -> u8 {
    // Pan Docs $FF00: bits 7-6 of P1 are unused and read 1 on hardware,
    // which is what the fixed $C0 contributes — only bits 5-4 (the
    // select lines) and 3-0 (the status nibble) are meaningful.
    0xC0 | (self.select & 0x30) | self.output()
  }

  pub fn write(&mut self, value: u8, mem: &mut crate::memory::Memory) {
    // Only the select lines (bits 5-4) are writable.
    self.select = value & 0x30;
    self.poll(mem);
  }

  /// Host input: press or release a button. Idempotent; edges (not
  /// levels) raise the interrupt.
  pub fn set_pressed(
    &mut self,
    button: Button,
    pressed: bool,
    mem: &mut crate::memory::Memory,
  ) {
    let mask = 1 << button.bit();
    if pressed {
      self.pressed |= mask;
    } else {
      self.pressed &= !mask;
    }
    self.poll(mem);
  }

  /// Host input: the whole held set at once, with each held button's
  /// [`Button::bit`] set. Replaces every button's state and polls once, so a
  /// change to several buttons raises the interrupt that pressing them one by
  /// one would.
  pub fn set_mask(&mut self, held: u8, mem: &mut crate::memory::Memory) {
    self.pressed = held;
    self.poll(mem);
  }
}

impl Joypad {
  /// Snapshot the joypad's latch state.
  ///
  /// `last_output` matters: it is the edge-detection baseline, and restoring
  /// without it would replay one stale edge on the next read.
  pub(crate) fn snapshot(&self) -> JoypadSaveState {
    JoypadSaveState {
      pressed: self.pressed,
      select: self.select,
      last_output: self.last_output,
    }
  }

  /// Restore the joypad's latch state.
  pub(crate) fn restore(&mut self, state: &JoypadSaveState) {
    self.pressed = state.pressed;
    self.select = state.select;
    self.last_output = state.last_output;
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::memory::Memory;

  fn joypad() -> (Joypad, Memory) {
    (Joypad::new(), Memory::new())
  }

  #[test]
  fn button_bits_are_const() {
    // Evaluated at compile time: Button::bit() is const.
    const A_BIT: u8 = Button::A.bit();
    assert_eq!(A_BIT, 4);
  }

  #[test]
  fn powers_up_reading_cf() {
    let (joy, _) = joypad();
    assert_eq!(joy.read(0xFF00), 0xCF);
  }

  #[test]
  fn idle_reads_all_ones() {
    let (mut joy, mut mem) = joypad();
    for select in [0x30u8, 0x20, 0x10, 0x00] {
      joy.write(select, &mut mem);
      let want = 0xC0 | select | 0x0F;
      assert_eq!(joy.read(0xFF00), want, "select {select:#04X}");
    }
    assert_eq!(mem.interrupt_flags() & 0x10, 0, "no interrupt while idle");
  }

  #[test]
  fn direction_and_button_groups() {
    let (mut joy, mut mem) = joypad();
    joy.set_pressed(Button::Right, true, &mut mem);
    joy.set_pressed(Button::A, true, &mut mem);

    joy.write(0x20, &mut mem); // directions
    assert_eq!(joy.read(0xFF00), 0xEE);
    joy.write(0x10, &mut mem); // buttons
    assert_eq!(joy.read(0xFF00), 0xDE);
    joy.write(0x00, &mut mem); // both: nibbles mix (AND)
    assert_eq!(joy.read(0xFF00), 0xCE);
    joy.write(0x30, &mut mem); // neither
    assert_eq!(joy.read(0xFF00), 0xFF);
  }

  #[test]
  fn only_select_bits_are_writable() {
    let (mut joy, mut mem) = joypad();
    joy.write(0xFF, &mut mem);
    assert_eq!(joy.read(0xFF00), 0xFF);
    joy.write(0x00, &mut mem);
    assert_eq!(joy.read(0xFF00), 0xCF);
  }

  #[test]
  fn press_edge_requests_interrupt() {
    let (mut joy, mut mem) = joypad();
    joy.write(0x10, &mut mem); // select buttons
    joy.set_pressed(Button::A, true, &mut mem);
    assert_eq!(mem.interrupt_flags() & 0x10, 0x10);
    // Re-pressing without release fires nothing new.
    mem.clear_interrupts();
    joy.set_pressed(Button::A, true, &mut mem);
    assert_eq!(mem.interrupt_flags() & 0x10, 0);
    // Release is a rising edge: no interrupt.
    joy.set_pressed(Button::A, false, &mut mem);
    assert_eq!(mem.interrupt_flags() & 0x10, 0);
  }

  #[test]
  fn unselected_presses_stay_silent() {
    let (mut joy, mut mem) = joypad();
    joy.write(0x20, &mut mem); // directions only
    joy.set_pressed(Button::Start, true, &mut mem);
    assert_eq!(mem.interrupt_flags() & 0x10, 0);
  }

  #[test]
  fn select_write_edge_requests_interrupt() {
    let (mut joy, mut mem) = joypad();
    joy.write(0x30, &mut mem); // nothing selected
    joy.set_pressed(Button::A, true, &mut mem); // silent
    assert_eq!(mem.interrupt_flags() & 0x10, 0);
    joy.write(0x10, &mut mem); // selecting the held button's group falls
    assert_eq!(mem.interrupt_flags() & 0x10, 0x10);
  }

  #[test]
  fn mask_raises_only_a_net_falling_edge() {
    // xorshift64: a spread of start states and target masks, each under every
    // select line.
    let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = move || {
      seed ^= seed << 13;
      seed ^= seed >> 7;
      seed ^= seed << 17;
      seed
    };
    for _ in 0..256 {
      let start = next() as u8;
      let target = next() as u8;
      for select in [0x30u8, 0x20, 0x10, 0x00] {
        let (mut joy, mut mem) = joypad();
        joy.set_mask(start, &mut mem);
        joy.write(select, &mut mem);
        let before = joy.read(0xFF00) & 0x0F;
        mem.clear_interrupts();

        joy.set_mask(target, &mut mem);
        let after = joy.read(0xFF00) & 0x0F;
        // The interrupt is a high-to-low fall of any presented bit, measured
        // across the whole update.
        let falls = before & !after != 0;
        let case =
          format!("start {start:#04X} target {target:#04X} sel {select:#04X}");
        assert_eq!(joy.pressed, target, "{case}: held");
        assert_eq!(mem.interrupt_flags() & 0x10 != 0, falls, "{case}: IF");
      }
    }
  }

  #[test]
  fn a_swap_that_keeps_a_line_low_raises_nothing() {
    // Right held, then released and A pressed in one update, with both groups
    // selected. P1 bit 0 is Right AND A: low before and after, so no edge.
    let (mut joy, mut mem) = joypad();
    joy.write(0x00, &mut mem);
    joy.set_pressed(Button::Right, true, &mut mem);
    mem.clear_interrupts();
    joy.set_mask(1 << Button::A.bit(), &mut mem);
    assert_eq!(mem.interrupt_flags() & 0x10, 0);
  }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct JoypadSaveState {
  pressed: u8,
  select: u8,
  last_output: u8,
}
