//! Native desktop wrappers over the portable core: the OS-backed
//! implementations of the abstractions the core defines but never
//! touches itself (wall clock, filesystem).
//!
//! - [`SystemClock`]: `RealTimeClock` from the OS clock. Inject with
//!   `Engine::set_clock` (the core defaults to [`FrozenClock`]).
//! - [`sav_path`], [`load_battery`], [`save_battery`]: file-backed
//!   persistence built on the core's byte-level battery API.
//!
//! [`FrozenClock`]: spelpojk::FrozenClock

pub mod audio;
pub mod dbg;
pub mod platform;
pub mod png;
pub mod video;
