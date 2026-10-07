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

/// Wall clock from the OS. Unavailable on wasm32 (no OS clock there),
/// where [`FrozenClock`] is the default instead.
pub struct SystemClock;

impl RealTimeClock for SystemClock {
  fn current_seconds(&self) -> u32 {
    std::time::SystemTime::now()
      .duration_since(std::time::UNIX_EPOCH)
      .map(|d| u32::try_from(d.as_secs()).unwrap_or(u32::MAX))
      .unwrap_or(0)
  }
}

/// Clock that never advances: RTC time moves only via explicit register
/// writes. Default on wasm32; also the deterministic choice for tests.
/// Hosts with their own time source (e.g. a browser calling
/// `performance.now`) inject it via `Emulator::set_clock`.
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
