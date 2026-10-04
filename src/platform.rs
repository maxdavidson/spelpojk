use crate::cartridge::{MotionSensor, RealTimeClock};

trait Platform {
  fn create_rtc() -> Box<dyn RealTimeClock>;
  fn create_motion_sensor() -> Box<dyn MotionSensor>;
}
