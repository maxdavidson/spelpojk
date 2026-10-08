//! Playable frontend: window + keyboard + audio.
//!
//! Usage: play <rom>
//! Keys: arrows = directions, Z = A, X = B, Enter = Start,
//! Space = Select, F12 = screenshot (`screenshots/play-NNNN.png`),
//! V = turbo (uncapped plus no-vsync), Esc = quit.
//!
//! Video is `pixels` (winit + wgpu): mailbox present mode where the
//! driver offers it (tear-free, VRR-friendly), vsync fallback
//! otherwise. Emulation runs at the exact GB rate (59.7275 Hz) into a
//! latest-only surface; pacing comes from the audio clock (produce
//! while the resampler queue runs low), falling back to a wall-clock
//! accumulator when no audio device exists.
//!
//! The ROM stays outside the repo (see `roms-local/`, gitignored).
//! Battery RAM (<rom>.sav) loads at boot and saves on exit.

use std::sync::Arc;
use std::time::{Duration, Instant};

use spelpojk::Button;
use spelpojk_desktop::{
  audio::{AudioOut, MAX_FRAMES_PER_WAKE, TARGET_FRAMES},
  platform, png, video,
};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

/// One frame = 154 lines x 456 T-cycles.
const FRAME_CYCLES: u64 = 154 * 456;

/// Physical-key game mapping (layout-independent).
fn game_button(key: PhysicalKey) -> Option<Button> {
  match key {
    PhysicalKey::Code(KeyCode::ArrowRight) => Some(Button::Right),
    PhysicalKey::Code(KeyCode::ArrowLeft) => Some(Button::Left),
    PhysicalKey::Code(KeyCode::ArrowUp) => Some(Button::Up),
    PhysicalKey::Code(KeyCode::ArrowDown) => Some(Button::Down),
    PhysicalKey::Code(KeyCode::KeyZ) => Some(Button::A),
    PhysicalKey::Code(KeyCode::KeyX) => Some(Button::B),
    PhysicalKey::Code(KeyCode::Enter) => Some(Button::Start),
    PhysicalKey::Code(KeyCode::Space) => Some(Button::Select),
    _ => None,
  }
}

struct Play {
  emu: spelpojk::Engine,
  rom_path: String,
  audio: Option<AudioOut>,
  window: Option<Arc<Window>>,
  pixels: Option<pixels::Pixels<'static>>,
  held: [bool; 8],
  shots: u32,
  shot: Vec<u8>,
  audio_retry: Instant,
  /// Turbo: uncapped emulation plus no-vsync present (V key).
  turbo: bool,
  /// Wall-clock fallback pacing (no audio device only).
  wall_acc: Duration,
  wall_last: Instant,
}

impl Play {
  /// Push held buttons, run one GB frame, feed audio.
  fn tick_frame(&mut self) {
    for (i, b) in [
      Button::Right,
      Button::Left,
      Button::Up,
      Button::Down,
      Button::A,
      Button::B,
      Button::Select,
      Button::Start,
    ]
    .iter()
    .enumerate()
    {
      self.emu.set_button_pressed(*b, self.held[i]);
    }
    self.emu.tick_cycles(FRAME_CYCLES);
    if let Some(audio) = &self.audio {
      audio.push(&self.emu.take_audio());
    } else {
      // Silent: still drain to bound APU memory. Always drained, even
      // when idle, for the same reason.
      let _ = self.emu.take_audio();
    }
  }

  fn screenshot(&mut self) {
    std::fs::create_dir_all("screenshots").ok();
    for (i, pixel) in self.emu.framebuffer().pixels.iter().enumerate() {
      let expand = |c: u16| (((c << 3) | (c >> 2)) & 0xFF) as u8;
      self.shot[i * 3] = expand(pixel & 0x1F);
      self.shot[i * 3 + 1] = expand((pixel >> 5) & 0x1F);
      self.shot[i * 3 + 2] = expand((pixel >> 10) & 0x1F);
    }
    let path = format!("screenshots/play-{:04}.png", self.shots);
    match png::write_png(&path, 160, 144, &self.shot) {
      Ok(()) => eprintln!("wrote {path}"),
      Err(e) => eprintln!("screenshot failed: {e}"),
    }
    self.shots += 1;
  }
  /// V toggles turbo: uncapped emulation plus no-vsync present.
  fn set_turbo(&mut self, turbo: bool) {
    if turbo == self.turbo {
      return;
    }
    self.turbo = turbo;
    if let Some(pixels) = &mut self.pixels {
      use pixels::wgpu::PresentMode;
      pixels.set_present_mode(if turbo {
        PresentMode::AutoNoVsync
      } else {
        PresentMode::AutoVsync
      });
      eprintln!(
        "(turbo {}: {} present)",
        if turbo { "on" } else { "off" },
        video::present_name(pixels.present_mode())
      );
    } else {
      eprintln!("(turbo {})", if turbo { "on" } else { "off" });
    }
  }
}

impl ApplicationHandler for Play {
  fn resumed(&mut self, elwt: &ActiveEventLoop) {
    if self.window.is_some() {
      return;
    }
    let window = Arc::new(
      elwt
        .create_window(
          Window::default_attributes()
            .with_title("spelpojk")
            .with_inner_size(LogicalSize::new(
              video::WIDTH * video::SCALE,
              video::HEIGHT * video::SCALE,
            )),
        )
        .expect("failed to open window"),
    );
    let (pixels, mode) = video::build_pixels(&window);
    eprintln!("(video: {mode} present)");
    self.pixels = Some(pixels);
    self.window = Some(window);
    self.wall_last = Instant::now();
  }

  fn window_event(
    &mut self,
    elwt: &ActiveEventLoop,
    _id: WindowId,
    event: WindowEvent,
  ) {
    match event {
      WindowEvent::CloseRequested => elwt.exit(),
      WindowEvent::Resized(size) => {
        if let Some(pixels) = &mut self.pixels {
          pixels
            .resize_surface(size.width, size.height)
            .expect("surface must resize");
        }
      }
      WindowEvent::RedrawRequested => {
        if let Some(pixels) = &mut self.pixels {
          if pixels.render().is_err() {
            elwt.exit();
          }
        }
      }
      WindowEvent::KeyboardInput { event, .. } => {
        let pressed = event.state == ElementState::Pressed;
        match event.physical_key {
          PhysicalKey::Code(KeyCode::Escape) if pressed => elwt.exit(),
          PhysicalKey::Code(KeyCode::F12) if pressed && !event.repeat => {
            self.screenshot();
          }
          PhysicalKey::Code(KeyCode::KeyV) if pressed && !event.repeat => {
            let turbo = !self.turbo;
            self.set_turbo(turbo);
          }
          _ => {
            if let Some(b) = game_button(event.physical_key) {
              self.held[b as usize] = pressed;
            }
          }
        }
      }
      _ => {}
    }
  }

  fn about_to_wait(&mut self, elwt: &ActiveEventLoop) {
    // Device appearing later (wake/unlock, headphones) is picked up
    // without a restart.
    if self.audio.is_none()
      && self.audio_retry.elapsed() > Duration::from_secs(5)
    {
      self.audio_retry = Instant::now();
      if let Some(retry) = AudioOut::try_new() {
        eprintln!("(audio output device found; sound on)");
        self.audio = Some(retry);
      }
    }

    let mut produced = 0u32;
    if self.turbo {
      // Turbo: no clock at all, as many frames as fit per wake. The
      // audio backlog cap drops the oldest, so memory stays bounded.
      while produced < 4 * MAX_FRAMES_PER_WAKE {
        self.tick_frame();
        produced += 1;
      }
    } else if self.audio.is_some() {
      // Audio clock: keep the resampler fed; the device sets the pace.
      while self.audio.as_ref().expect("audio checked").queued_frames()
        < TARGET_FRAMES
        && produced < MAX_FRAMES_PER_WAKE
      {
        self.tick_frame();
        produced += 1;
      }
    } else {
      // No audio clock: exact-GB-rate wall accumulator.
      let now = Instant::now();
      self.wall_acc += now - self.wall_last;
      self.wall_last = now;
      while self.wall_acc >= video::FRAME_PERIOD
        && produced < MAX_FRAMES_PER_WAKE
      {
        self.tick_frame();
        produced += 1;
        self.wall_acc -= video::FRAME_PERIOD;
      }
      // Late after a stall: drop backlog, don't sprint.
      if self.wall_acc > 4 * video::FRAME_PERIOD {
        self.wall_acc = Duration::ZERO;
      }
    }

    if produced > 0 {
      if let (Some(pixels), Some(window)) = (&mut self.pixels, &self.window) {
        video::blit_bgr555(pixels.frame_mut(), &self.emu.framebuffer().pixels);
        window.request_redraw();
      }
    } else {
      // Nothing produced (audio queue full / frame not due): yield
      // briefly instead of spinning. Input stays responsive and the
      // loop no longer depends on OS events to wake up.
      std::thread::sleep(Duration::from_millis(1));
    }
    // Self-driven: never wait on the OS for the next wakeup (with
    // ControlFlow::Wait the loop only advances on window events).
    elwt.set_control_flow(ControlFlow::Poll);
  }

  fn exiting(&mut self, _elwt: &ActiveEventLoop) {
    platform::save_battery(&self.emu, &self.rom_path);
  }
}

fn main() {
  let rom_path = std::env::args()
    .nth(1)
    .unwrap_or_else(|| panic!("Usage: play <rom>"));
  // Audio: silent fallback when no output device is available.
  let mut audio = AudioOut::try_new();
  if audio.is_none() {
    eprintln!("(no audio output device; running silent)");
  }
  let mut app = Play {
    emu: platform::boot(&rom_path),
    rom_path,
    audio,
    window: None,
    pixels: None,
    held: [false; 8],
    shots: 0,
    shot: vec![0u8; 160 * 144 * 3],
    audio_retry: Instant::now(),
    turbo: false,
    wall_acc: Duration::ZERO,
    wall_last: Instant::now(),
  };
  eprintln!(
    "arrows=directions Z=A X=B Enter=Start Space=Select F12=shot V=turbo Esc=quit"
  );
  EventLoop::new()
    .expect("event loop must start")
    .run_app(&mut app)
    .expect("event loop must run");
}
