use bitflags::bitflags;

bitflags! {
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub struct Features: u8 {
    const RAM = 1 << 0;
    const BATTERY = 1 << 1;
    const RTC = 1 << 2;
    const RUMBLE = 1 << 3;
    const MOTION_SENSOR = 1 << 4;
  }
}

pub trait RealTimeClock {
  /// Returns seconds elapsed since an arbitrary epoch.
  /// Only differences matter - absolute value is meaningless to the Game Boy.
  fn current_seconds(&self) -> u32;
}

/// Clock that never advances: RTC time moves only via explicit register
/// writes. The core default everywhere (including wasm32, which has no
/// OS clock). Frontends with a real time source inject it through
/// `Emulator::set_clock` — see the desktop crate's `SystemClock` and the
/// wasm bridge's host-driven clock. Also the deterministic choice for
/// tests.
#[derive(Default)]
pub struct FrozenClock;

impl RealTimeClock for FrozenClock {
  fn current_seconds(&self) -> u32 {
    0
  }
}

pub trait MotionSensor {
  fn read_x(&self) -> i16;
  fn read_y(&self) -> i16;
}
