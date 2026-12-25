//! Playable desktop frontend: a pixels window with audio.
//!
//! Usage: play <rom>
//! Arrows = D-pad, X = A, Z = B, Enter = Start, Space = Select.
//! P = pause, V = turbo (uncapped, no vsync), Q, Esc or Ctrl-C = quit.
//! Audio plays while running and mutes while paused. Battery saves every 30 s
//! while cartridge RAM changes, and on exit.

use std::process::ExitCode;
use std::time::{Duration, Instant};

use spelpojk_core::Button;
use spelpojk_play::audio::{AudioOut, MAX_FRAMES_PER_WAKE, TARGET_FRAMES};
use spelpojk_play::{platform, video};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, Modifiers, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode as WKey, PhysicalKey};
use winit::window::Window;

/// One frame = 154 lines x 456 T-cycles.
const FRAME_CYCLES: u64 = 154 * 456;

/// How long the loop sleeps between checks of the audio backlog.
const IDLE_CHECK: Duration = Duration::from_millis(4);

/// How often the battery file is rewritten while running, if cartridge RAM
/// changed. Matches the web player's autosave interval.
const BATTERY_FLUSH_EVERY: Duration = Duration::from_secs(30);

/// Buttons in `Button` discriminant order, which is the order `held` uses.
const BUTTONS: [Button; 8] = [
  Button::Right,
  Button::Left,
  Button::Up,
  Button::Down,
  Button::A,
  Button::B,
  Button::Select,
  Button::Start,
];

/// Physical-key game mapping (layout-independent).
fn game_button(key: PhysicalKey) -> Option<Button> {
  match key {
    PhysicalKey::Code(WKey::ArrowRight) => Some(Button::Right),
    PhysicalKey::Code(WKey::ArrowLeft) => Some(Button::Left),
    PhysicalKey::Code(WKey::ArrowUp) => Some(Button::Up),
    PhysicalKey::Code(WKey::ArrowDown) => Some(Button::Down),
    PhysicalKey::Code(WKey::KeyX) => Some(Button::A),
    PhysicalKey::Code(WKey::KeyZ) => Some(Button::B),
    PhysicalKey::Code(WKey::Enter) => Some(Button::Start),
    PhysicalKey::Code(WKey::Space) => Some(Button::Select),
    _ => None,
  }
}

/// Report a failure the frontend cannot run without, and quit.
fn exit_on_error(elwt: &ActiveEventLoop, err: &dyn std::fmt::Display) {
  eprintln!("error: {err}");
  elwt.exit();
}

struct App {
  emu: spelpojk_core::Engine,
  rom_path: String,
  audio: Option<AudioOut>,
  window: Option<std::sync::Arc<Window>>,
  pixels: Option<pixels::Pixels<'static>>,
  held: [bool; 8],
  paused: bool,
  turbo: bool,
  wall_acc: Duration,
  wall_last: Instant,
  /// Latest modifier state, tracked from `ModifiersChanged` events:
  /// winit's `KeyboardInput` does not carry modifiers itself.
  mods: Modifiers,
  /// Battery write count at the last battery flush, and when that was.
  battery_flushed: u32,
  battery_flushed_at: Instant,
}

impl App {
  /// Run one emulated frame with the current button state, and feed audio.
  fn tick_frame(&mut self) {
    for (i, b) in BUTTONS.iter().enumerate() {
      self.emu.set_button_pressed(*b, self.held[i]);
    }
    self.emu.tick_cycles(FRAME_CYCLES);
    // Drained even without audio, so the engine's buffer stays bounded.
    let samples = self.emu.take_audio();
    if let Some(audio) = &self.audio {
      audio.push(&samples);
    }
  }

  /// Rewrite the battery file once every `BATTERY_FLUSH_EVERY`, but only if
  /// cartridge RAM changed since the last write. A crash loses at most that
  /// interval; a clean exit still writes in `exiting`.
  fn flush_battery_if_due(&mut self) {
    let writes = self.emu.battery_writes();
    if writes == self.battery_flushed
      || self.battery_flushed_at.elapsed() < BATTERY_FLUSH_EVERY
    {
      return;
    }
    platform::save_battery(&self.emu, &self.rom_path);
    self.battery_flushed = writes;
    self.battery_flushed_at = Instant::now();
  }

  /// Switch the present mode. Turbo presents without vsync.
  fn set_turbo(&mut self, on: bool) {
    self.turbo = on;
    if let Some(pixels) = &mut self.pixels {
      use pixels::wgpu::PresentMode;
      pixels.set_present_mode(if on {
        PresentMode::AutoNoVsync
      } else {
        PresentMode::AutoVsync
      });
    }
  }
}

impl ApplicationHandler for App {
  fn resumed(&mut self, elwt: &ActiveEventLoop) {
    if self.window.is_some() {
      return;
    }
    let window = match video::build_window(elwt, "spelpojk") {
      Ok(window) => window,
      Err(e) => return exit_on_error(elwt, &e),
    };
    let (pixels, mode) = match video::build_pixels(&window) {
      Ok(built) => built,
      Err(e) => return exit_on_error(elwt, &e),
    };
    eprintln!("video: {mode} present");
    self.pixels = Some(pixels);
    self.window = Some(window);
    self.wall_last = Instant::now();
  }

  fn window_event(
    &mut self,
    elwt: &ActiveEventLoop,
    _id: winit::window::WindowId,
    event: WindowEvent,
  ) {
    match event {
      WindowEvent::CloseRequested => elwt.exit(),
      WindowEvent::Resized(size) => {
        // A minimised window reports 0x0, which the surface cannot take.
        // Skip it; the next real size resizes.
        if size.width == 0 || size.height == 0 {
          return;
        }
        if let Some(pixels) = &mut self.pixels
          && let Err(err) = pixels.resize_surface(size.width, size.height)
        {
          eprintln!("could not resize the surface: {err}");
        }
      }
      WindowEvent::RedrawRequested => {
        if let (Some(pixels), Some(window)) = (&mut self.pixels, &self.window) {
          // Blit here rather than in about_to_wait so the copy into the
          // staging buffer and the upload+present are one step: with a
          // non-blocking present mode, about_to_wait can run again
          // between the two and the surface would show a frame that
          // was never the one requested.
          if window.is_minimized() != Some(true) {
            video::blit_bgr555(pixels.frame_mut(), self.emu.completed_frame());
            if pixels.render().is_err() {
              elwt.exit();
            }
          }
        }
      }
      // The key-up of a key held here goes to the window that takes the focus.
      WindowEvent::Focused(false) => self.held = [false; 8],
      WindowEvent::ModifiersChanged(mods) => self.mods = mods,
      WindowEvent::KeyboardInput { event, .. } => {
        let pressed = event.state == ElementState::Pressed;
        let repeat = event.repeat;
        match event.physical_key {
          PhysicalKey::Code(WKey::KeyP) if pressed && !repeat => {
            self.paused = !self.paused;
          }
          PhysicalKey::Code(WKey::KeyV) if pressed && !repeat => {
            self.set_turbo(!self.turbo);
          }
          PhysicalKey::Code(WKey::KeyQ) if pressed && !repeat => elwt.exit(),
          PhysicalKey::Code(WKey::KeyC)
            if pressed && self.mods.state().control_key() =>
          {
            elwt.exit();
          }
          PhysicalKey::Code(WKey::Escape) if pressed => elwt.exit(),
          key => {
            if let Some(b) = game_button(key) {
              self.held[b as usize] = pressed;
            }
          }
        }
      }
      _ => {}
    }
  }

  fn about_to_wait(&mut self, elwt: &ActiveEventLoop) {
    // Mute while paused: holding the last value would buzz, and a stale
    // backlog would burst on resume.
    if let Some(audio) = &self.audio {
      audio.set_muted(self.paused);
    }

    let mut produced = false;
    if self.paused || self.turbo {
      // Neither runs on the wall clock, so keep it current: without this, the
      // first frame after would add the whole time spent there.
      self.wall_acc = Duration::ZERO;
      self.wall_last = Instant::now();
    }
    if self.paused {
      // Nothing runs.
    } else if self.turbo {
      // Turbo: no clock at all, as many frames as fit per wake. The audio
      // backlog cap drops the oldest, so memory stays bounded.
      for _ in 0..4 * MAX_FRAMES_PER_WAKE {
        self.tick_frame();
        produced = true;
      }
    } else if self.audio.is_some() {
      // Audio clock: keep the resampler fed; the device sets the pace.
      let mut n = 0u32;
      while self.audio.as_ref().expect("audio checked").queued_frames()
        < TARGET_FRAMES
        && n < MAX_FRAMES_PER_WAKE
      {
        self.tick_frame();
        produced = true;
        n += 1;
      }
    } else {
      // No audio clock: exact-GB-rate wall accumulator.
      let now = Instant::now();
      self.wall_acc += now - self.wall_last;
      self.wall_last = now;
      // A stall is not paid back as a burst: at most a few frames are owed.
      self.wall_acc =
        self.wall_acc.min(MAX_FRAMES_PER_WAKE * video::FRAME_PERIOD);
      while self.wall_acc >= video::FRAME_PERIOD {
        self.tick_frame();
        produced = true;
        self.wall_acc -= video::FRAME_PERIOD;
      }
    }

    if produced && let Some(window) = &self.window {
      window.request_redraw();
    }
    self.flush_battery_if_due();
    // Turbo is uncapped on purpose, so it keeps polling. Everything else
    // sleeps until the next check: the audio backlog drains at the device
    // rate, so checking every few milliseconds is enough. Spinning here
    // (or sleeping 1 ms inside the loop) burned a noticeable share of a core.
    elwt.set_control_flow(if self.turbo {
      ControlFlow::Poll
    } else {
      ControlFlow::WaitUntil(Instant::now() + IDLE_CHECK)
    });
  }

  fn exiting(&mut self, _elwt: &ActiveEventLoop) {
    platform::save_battery(&self.emu, &self.rom_path);
  }
}

fn main() -> ExitCode {
  match run() {
    Ok(()) => ExitCode::SUCCESS,
    Err(e) => {
      eprintln!("error: {e}");
      ExitCode::FAILURE
    }
  }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
  let rom_path = std::env::args().nth(1).ok_or("usage: play <rom>")?;

  let emu = platform::boot(&rom_path)?;
  let battery_flushed = emu.battery_writes();
  let mut app = App {
    emu,
    rom_path,
    audio: AudioOut::new(),
    window: None,
    pixels: None,
    held: [false; 8],
    paused: false,
    turbo: false,
    wall_acc: Duration::ZERO,
    wall_last: Instant::now(),
    mods: Modifiers::default(),
    battery_flushed,
    battery_flushed_at: Instant::now(),
  };
  if app.audio.is_none() {
    eprintln!("(no audio output device; running silent)");
  }
  EventLoop::new()?.run_app(&mut app)?;
  Ok(())
}
