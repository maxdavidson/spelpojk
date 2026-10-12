//! Interactive debugger: pixels video window plus a terminal pane
//! with live internals.
//!
//! Usage: tui <rom>
//! Video runs in its own window (arrows, X = A, Z = B, Enter = Start,
//! Space = Select, Esc = quit); the terminal shows CPU registers,
//! disassembly at PC, PPU registers, palettes, and stack — a normal
//! 80-column window is plenty. Terminal keys: P = run/pause, N = step
//! one frame, S = step one instruction, F12 = screenshot
//! (`screenshots/tui-NNNN.png`), Q or Ctrl-C = quit. Quitting works
//! from either window, and closing either window exits the app.
//! Audio plays while running and mutes while paused; battery saves on
//! exit.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use spelpojk::Button;
use spelpojk_desktop::audio::{AudioOut, MAX_FRAMES_PER_WAKE, TARGET_FRAMES};
use spelpojk_desktop::dbg::{self, Control, Shared};
use spelpojk_desktop::{platform, png, video};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, Modifiers, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{KeyCode as WKey, PhysicalKey};
use winit::window::Window;

/// One frame = 154 lines x 456 T-cycles.
const FRAME_CYCLES: u64 = 154 * 456;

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

/// BGR555 word to terminal RGB.
fn rgb555(pixel: u16) -> Color {
  // let expand = |c: u16| (((c << 3) | (c >> 2)) & 0xFF) as u8;
  // Color::Rgb(
  //   expand(pixel & 0x1F),
  //   expand((pixel >> 5) & 0x1F),
  //   expand((pixel >> 10) & 0x1F),
  // )
  let scale = |c: u16| ((c * 5 + 15) / 31) as u8; // Rounds 0..31 to 0..5
  Color::Indexed(
    16 + 36 * scale(pixel & 0x1F)
      + 6 * scale((pixel >> 5) & 0x1F)
      + scale((pixel >> 10) & 0x1F),
  )
}

/// CPU registers plus newest-first PC trace (no disassembly).
fn cpu_lines(snap: &spelpojk_desktop::dbg::DebugSnapshot) -> Vec<Line<'_>> {
  let mut left: Vec<Line> = Vec::new();
  match snap.regs {
    Some(r) => {
      left.push(Line::from(format!(
        "PC #{:04X} SP #{:04X} {} {}",
        r.pc(),
        r.sp(),
        if r.ime() { "IME" } else { "---" },
        if r.halt() { "HALT" } else { "    " },
      )));
      left.push(Line::from(format!(
        "A{:02X} F{:02X} B{:02X} C{:02X} D{:02X} E{:02X} H{:02X} L{:02X}",
        r.a(),
        r.f(),
        r.b(),
        r.c(),
        r.d(),
        r.e(),
        r.h(),
        r.l(),
      )));
    }
    None => left.push(Line::from("...")),
  }
  // Newest-first PC trace: an idle loop (HALT/delay) reads as a
  // repeating handful, a stuck CPU as one address, live code as churn.
  let trace_row = |addrs: &[u16]| {
    addrs
      .iter()
      .map(|a| format!(" {a:04X}"))
      .collect::<String>()
  };
  left.push(Line::from(format!("T{}", trace_row(&snap.pc_trace[..4]))));
  left.push(Line::from(format!(" {}", trace_row(&snap.pc_trace[4..]))));
  left.push(Line::from(format!(
    "IE {:02X} IF {:02X}",
    snap.ppu.ie, snap.ppu.iff,
  )));
  // Stack: SP plus the 32 bytes it can address, four rows of eight.
  left.push(Line::from(format!("SP #{:04X}:", snap.sp)));
  for row in 0..4 {
    left.push(Line::from(
      snap.stack[row * 8..row * 8 + 8]
        .iter()
        .map(|b| format!(" {b:02X}"))
        .collect::<String>(),
    ));
  }
  left.push(Line::from(""));
  left
}

/// Content rows available inside one bordered column.
fn content_rows(height: u16) -> usize {
  // Total minus status line minus block borders.
  usize::from(height).saturating_sub(1 + 2)
}

/// Right-column sections (each fits ~30 cols, no scrolling).
fn apu_lines(snap: &spelpojk_desktop::dbg::DebugSnapshot) -> Vec<Line<'_>> {
  let mut right: Vec<Line> = Vec::new();
  // Audio: channel NR blocks plus wave RAM, all bus reads.
  let on = |bit: u8| {
    if snap.apu_nr52 & (1 << bit) != 0 {
      char::from(b'0' + bit)
    } else {
      '-'
    }
  };
  right.push(Line::from(format!(
    "NR52 {:02X}{} {}{}{}{} 50 {:02X} 51 {:02X}",
    snap.apu_nr52,
    if snap.apu_nr52 & 0x80 != 0 {
      "ON"
    } else {
      "--"
    },
    on(0),
    on(1),
    on(2),
    on(3),
    snap.apu_nr50,
    snap.apu_nr51,
  )));
  for (ch, regs) in snap.apu_ch.iter().enumerate() {
    let mut spans = vec![Span::from(format!("CH{} ", ch + 1))];
    let live = if ch % 2 == 0 { 5 } else { 4 };
    if live == 4 {
      // CH2/CH4 have no sweep/wave slot: pad the column so NRx1-NRx4
      // line up under CH1/CH3's NRx0-NRx4.
      spans.push(Span::from("-- "));
    }
    for b in regs.iter().take(live) {
      spans.push(Span::from(format!("{b:02X} ")));
    }
    right.push(Line::from(spans));
  }
  // Wave RAM as one dense row: 16 bytes of hex fits the column.
  right.push(Line::from(format!(
    "W {}",
    snap
      .apu_wave
      .iter()
      .map(|b| format!("{b:02X}"))
      .collect::<Vec<_>>()
      .join(""),
  )));
  right
}

fn cart_lines(snap: &spelpojk_desktop::dbg::DebugSnapshot) -> Vec<Line<'_>> {
  let mut right: Vec<Line> = Vec::new();
  // Cartridge: header metadata, live banks, timer, banking.
  let mut title = snap.cart_title.clone();
  title.truncate(30);
  let mut feat = String::new();
  for (bit, name) in
    [(1, "RAM"), (2, "BAT"), (4, "RTC"), (8, "RUM"), (16, "MOT")]
  {
    if snap.cart_feat & bit != 0 {
      if !feat.is_empty() {
        feat.push('+');
      }
      feat += name;
    }
  }
  if feat.is_empty() {
    feat = "-".to_string();
  }
  right.push(Line::from(title));
  right.push(Line::from(format!(
    "{} {} {}",
    snap.cart_mapper,
    feat,
    if snap.cgb { "CGB" } else { "DMG" },
  )));
  right.push(Line::from(format!(
    "ROMbnk {:<3} RAMbnk {} {}",
    snap.mapper.rom_bank(),
    snap
      .mapper
      .ram_bank()
      .map(|b| b.to_string())
      .unwrap_or_else(|| "RTC".to_string()),
    if snap.mapper.ram_enabled() {
      "on"
    } else {
      "off"
    },
  )));
  right.push(Line::from(format!(
    "DIV {:02X} TIMA {:02X} TMA {:02X} SVBK {:02X}",
    snap.timer[0], snap.timer[1], snap.timer[2], snap.svbk,
  )));
  right
}

fn ppu_lines(snap: &spelpojk_desktop::dbg::DebugSnapshot) -> Vec<Line<'_>> {
  let mut right: Vec<Line> = Vec::new();
  // PPU registers, palettes, stack.
  let p = snap.ppu;

  // Labels padded to one width so values read down columns.
  right.push(Line::from(format!(
    "LCDC {:02X}  STAT {:02X}  LY   {:02X}  LYC  {:02X}",
    p.lcdc, p.stat, p.ly, p.lyc,
  )));
  right.push(Line::from(format!(
    "SCY  {:02X}  SCX  {:02X}  WY   {:02X}  WX   {:02X}",
    p.scy, p.scx, p.wy, p.wx,
  )));
  right.push(Line::from(format!(
    "BGP  {:02X}  OBP0 {:02X}  OBP1 {:02X}  VBK  {:02X}",
    p.bgp, p.obp0, p.obp1, p.vbk,
  )));
  if snap.cgb {
    // CGB: eight background and eight object palettes from palette
    // RAM, four entries per row. Each entry is a four-cell colour
    // patch, one cell per shade, so all sixteen fit the column.
    for (tag, bank) in [("B", &snap.bg_pal), ("O", &snap.obj_pal)] {
      for base in [0usize, 4] {
        let mut spans = Vec::new();
        for i in base..base + 4 {
          spans.push(Span::from(format!("{tag}{i}")));
          for w in bank[i] {
            spans.push(Span::styled(" ", Style::new().bg(rgb555(w))));
          }
          spans.push(Span::from("  "));
        }
        right.push(Line::from(spans));
      }
    }
  } else {
    // DMG: one BG pan and two OBJ pans drive every shade, so each gets
    // its own row with a wide strip beside the raw register value.
    for (label, pan) in [("BG", p.bgp), ("O0", p.obp0), ("O1", p.obp1)] {
      let mut spans = vec![Span::from(format!("{label} {pan:02X}  "))];
      for shade in 0..4 {
        let gray = spelpojk::DMG_GRAY[usize::from((pan >> (shade * 2)) & 3)];
        for _ in 0..4 {
          spans.push(Span::styled(" ", Style::new().bg(rgb555(gray))));
        }
      }
      right.push(Line::from(spans));
    }
  }
  right
}

fn render(frame: &mut Frame, shared: &Shared) {
  let area = frame.area();
  let snap = shared.snap.lock().expect("snapshot lock must not fail");
  let ctl = shared.ctl.lock().expect("control lock must not fail");
  let msg = shared.msg.lock().expect("status lock must not fail");
  if area.width < 80 || area.height < 24 {
    frame
      .render_widget(Paragraph::new("terminal too small (want 80x24)"), area);
    return;
  }
  let mut left = cpu_lines(&snap);
  // Disassembly fills whatever rows the cpu view leaves behind.
  let inner = content_rows(area.height).saturating_sub(left.len());
  let (first, rest) = snap.disasm.split_at(1.min(snap.disasm.len()));
  for line in first {
    left.push(Line::from(format!("> {line}")));
  }
  left.extend(
    rest
      .iter()
      .take(inner.saturating_sub(1))
      .map(|line| Line::from(format!("  {line}"))),
  );

  let state = if ctl.paused {
    "PAUSED"
  } else if ctl.turbo {
    "TURBO"
  } else {
    "RUN"
  };
  let status = Line::from(format!(
    "{state} f{} {:.0}fps | P pause N frame S instr V turbo F12 shot Q quit | {msg}",
    snap.frame, snap.fps,
  ));
  let rows = Layout::default()
    .direction(Direction::Vertical)
    .constraints([Constraint::Min(1), Constraint::Length(1)])
    .split(area);
  // Column minimums match the widest line on each side; extra width
  // stays empty inside the boxes.
  let cols = Layout::default()
    .direction(Direction::Horizontal)
    .constraints([Constraint::Min(40), Constraint::Min(38)])
    .split(rows[0]);
  frame.render_widget(
    Paragraph::new(left)
      .block(Block::default().borders(Borders::ALL).title("cpu")),
    cols[0],
  );

  // Right column: ppu, apu and cart as three bordered boxes stacked
  // vertically, each titled in its own top border. Their rows are
  // budgeted up front; rows still spare become blank spacing between
  // the boxes, so taller terminals spread out instead of stretching.
  let boxes = [
    ("ppu", ppu_lines(&snap)),
    ("apu", apu_lines(&snap)),
    ("cart", cart_lines(&snap)),
  ];
  let heights: Vec<u16> = boxes
    .iter()
    .map(|(_, body)| body.len() as u16 + 2)
    .collect();
  let spare = rows[0].height.saturating_sub(heights.iter().sum::<u16>());
  let gaps = [spare / 2, spare - spare / 2];
  // Boxes and their spacers interleave, so remember which rect each
  // box owns instead of assuming they come out back to back.
  let mut splits = Vec::new();
  let mut slots = Vec::new();
  for (i, h) in heights.iter().enumerate() {
    slots.push(splits.len());
    splits.push(Constraint::Length(*h));
    if let Some(gap) = gaps.get(i).copied().filter(|gap| *gap > 0) {
      splits.push(Constraint::Length(gap));
    }
  }
  let right = Layout::default()
    .direction(Direction::Vertical)
    .constraints(splits)
    .split(cols[1]);
  for (slot, (title, body)) in slots.into_iter().zip(boxes) {
    frame.render_widget(
      Paragraph::new(body)
        .block(Block::default().borders(Borders::ALL).title(title)),
      right[slot],
    );
  }
  frame.render_widget(Paragraph::new(status), rows[1]);
}

/// Terminal side: renders snapshots, forwards keys to [`Control`].
/// Returns when quit is requested or the emu thread is done.
fn tui_thread(shared: Arc<Shared>) {
  let mut terminal = ratatui::init();
  loop {
    // Check quit every iteration, not only on key events: the video
    // window (or the OS) can request it, and main joins this thread on
    // exit. Only checking keys would hang there waiting for input.
    if shared.ctl.lock().expect("control lock must not fail").quit {
      break;
    }
    if event::poll(Duration::from_millis(100)).unwrap_or(false) {
      if let Ok(Event::Key(key)) = event::read() {
        let mut ctl: std::sync::MutexGuard<Control> =
          shared.ctl.lock().expect("control lock must not fail");
        // Steps act on press and on held-key repeat, so holding the
        // key walks forward; toggles act on press only.
        if key.kind == KeyEventKind::Press || key.kind == KeyEventKind::Repeat {
          let repeat = key.kind == KeyEventKind::Repeat;
          match key.code {
            KeyCode::Char('p' | 'P') if !repeat => ctl.paused = !ctl.paused,
            KeyCode::Char('n' | 'N') => {
              ctl.paused = true;
              ctl.step_frames += 1;
            }
            KeyCode::Char('s' | 'S') => {
              ctl.paused = true;
              ctl.step_instrs += 1;
            }
            KeyCode::F(12) if !repeat => ctl.screenshot = true,
            // Raw mode: Ctrl-C arrives as a key, not a signal.
            KeyCode::Char('c' | 'C')
              if key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
              ctl.quit = true;
            }
            KeyCode::Char('v' | 'V') if !repeat => {
              ctl.turbo = !ctl.turbo;
            }
            KeyCode::Char('q' | 'Q') if !repeat => ctl.quit = true,
            _ => {}
          }
        }
        if ctl.quit {
          break;
        }
      }
    }
    terminal.draw(|f| render(f, &shared)).ok();
  }
  ratatui::restore();
}

struct DbgApp {
  emu: spelpojk::Engine,
  rom_path: String,
  shared: Arc<Shared>,
  audio: Option<AudioOut>,
  window: Option<Arc<Window>>,
  pixels: Option<pixels::Pixels<'static>>,
  held: [bool; 8],
  frame: u64,
  shots: u32,
  shot: Vec<u8>,
  trace: [u16; 8],
  turbo_applied: bool,
  fps_frames: u32,
  fps_mark: Instant,
  fps: f32,
  wall_acc: Duration,
  wall_last: Instant,
  /// Latest modifier state, tracked from ModifiersChanged events:
  /// winit's KeyboardInput does not carry modifiers itself.
  mods: Modifiers,
}

impl DbgApp {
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
      let _ = self.emu.take_audio(); // silent: drain to bound memory
    }
    self.frame += 1;
    self.fps_frames += 1;
  }

  fn screenshot(&mut self) {
    std::fs::create_dir_all("screenshots").ok();
    for (i, pixel) in self.emu.completed_frame().iter().enumerate() {
      let expand = |c: u16| (((c << 3) | (c >> 2)) & 0xFF) as u8;
      self.shot[i * 3] = expand(pixel & 0x1F);
      self.shot[i * 3 + 1] = expand((pixel >> 5) & 0x1F);
      self.shot[i * 3 + 2] = expand((pixel >> 10) & 0x1F);
    }
    let path = format!("screenshots/tui-{:04}.png", self.shots);
    let mut msg = self.shared.msg.lock().expect("status lock must not fail");
    match png::write_png(&path, 160, 144, &self.shot) {
      Ok(()) => *msg = format!("wrote {path}"),
      Err(e) => *msg = format!("screenshot failed: {e}"),
    }
    self.shots += 1;
  }
}

impl ApplicationHandler for DbgApp {
  fn resumed(&mut self, elwt: &ActiveEventLoop) {
    if self.window.is_some() {
      return;
    }
    let window = Arc::new(
      elwt
        .create_window(
          Window::default_attributes()
            .with_title("spelpojk dbg")
            .with_inner_size(winit::dpi::LogicalSize::new(
              video::WIDTH * video::SCALE,
              video::HEIGHT * video::SCALE,
            )),
        )
        .expect("failed to open window"),
    );
    let (pixels, mode) = video::build_pixels(&window);
    {
      let mut msg = self.shared.msg.lock().expect("status lock must not fail");
      *msg = format!("video: {mode} present");
    }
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
      WindowEvent::ModifiersChanged(mods) => self.mods = mods,
      WindowEvent::KeyboardInput { event, .. } => {
        let pressed = event.state == ElementState::Pressed;
        // Debugger keys work here too: stepping must not depend on
        // which of the two windows holds keyboard focus.
        if pressed || event.repeat {
          let mut ctl =
            self.shared.ctl.lock().expect("control lock must not fail");
          let repeat = event.repeat;
          match event.physical_key {
            PhysicalKey::Code(WKey::KeyP) if !repeat => {
              ctl.paused = !ctl.paused;
            }
            PhysicalKey::Code(WKey::KeyN) => {
              ctl.paused = true;
              ctl.step_frames += 1;
            }
            PhysicalKey::Code(WKey::KeyS) => {
              ctl.paused = true;
              ctl.step_instrs += 1;
            }
            PhysicalKey::Code(WKey::KeyV) if !repeat => {
              ctl.turbo = !ctl.turbo;
            }
            PhysicalKey::Code(WKey::F12) if !repeat => {
              ctl.screenshot = true;
            }
            PhysicalKey::Code(WKey::KeyQ) if !repeat => {
              ctl.quit = true;
            }
            // Ctrl-C closes the app from either window.
            PhysicalKey::Code(WKey::KeyC)
              if pressed && self.mods.state().control_key() =>
            {
              ctl.quit = true;
            }
            _ => {}
          }
          if ctl.quit {
            elwt.exit();
            return;
          }
        }
        match event.physical_key {
          PhysicalKey::Code(WKey::Escape) if pressed => elwt.exit(),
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
    let (paused, step_f, step_i, shot, turbo, quit) = {
      let mut ctl = self.shared.ctl.lock().expect("control lock must not fail");
      let out = (
        ctl.paused,
        ctl.step_frames,
        ctl.step_instrs,
        ctl.screenshot,
        ctl.turbo,
        ctl.quit,
      );
      ctl.step_frames = 0;
      ctl.step_instrs = 0;
      ctl.screenshot = false;
      out
    };
    if quit {
      elwt.exit();
      return;
    }
    // Apply present-mode switches (V key, either window).
    if turbo != self.turbo_applied {
      self.turbo_applied = turbo;
      if let Some(pixels) = &mut self.pixels {
        use pixels::wgpu::PresentMode;
        pixels.set_present_mode(if turbo {
          PresentMode::AutoNoVsync
        } else {
          PresentMode::AutoVsync
        });
        let mut msg =
          self.shared.msg.lock().expect("status lock must not fail");
        *msg = format!(
          "turbo {}: {} present",
          if turbo { "on" } else { "off" },
          video::present_name(pixels.present_mode())
        );
      }
    }
    let mut produced = false;
    // Mute while paused (no pending steps): holding the last value
    // would buzz, and stale backlog would burst on resume.
    if let Some(audio) = &self.audio {
      audio.set_muted(paused && step_f == 0 && step_i == 0);
    }
    // No-audio wall clock: exact-GB-rate accumulator. Refreshed here so
    // a pause does not bank wall time: without this, `wall_last` goes
    // stale while paused and the first resume tick would add the whole
    // pause duration (clamped away below, but only by accident).
    if paused && step_f == 0 && step_i == 0 {
      self.wall_acc = Duration::ZERO;
      self.wall_last = Instant::now();
    }
    if step_f > 0 {
      // Single-stepping is immediate, never clock-gated.
      for _ in 0..step_f.min(600) {
        self.tick_frame();
        produced = true;
      }
      self.wall_acc = Duration::ZERO;
    } else if !paused {
      if turbo {
        // Turbo: no clock at all, as many frames as fit per wake. The
        // audio backlog cap drops the oldest, so memory stays bounded.
        // Gated on running: paused stays paused even with turbo armed
        // (it takes effect on resume).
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
        while self.wall_acc >= video::FRAME_PERIOD {
          self.tick_frame();
          produced = true;
          self.wall_acc -= video::FRAME_PERIOD;
        }
        if self.wall_acc > 4 * video::FRAME_PERIOD {
          self.wall_acc = Duration::ZERO;
        }
      }
    } else if step_i > 0 {
      for _ in 0..step_i {
        // Shorter than any instruction: exactly one runs each tick.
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
        self.emu.tick_cycles(1);
        if let Some(audio) = &self.audio {
          audio.push(&self.emu.take_audio());
        } else {
          let _ = self.emu.take_audio();
        }
      }
    }

    if shot {
      self.screenshot();
    }

    // Publish for the TUI; skip (don't block) if it is mid-render.
    // The fps counter rides along: per-second frame count (tallied in
    // tick_frame), zeroed while paused.
    let mark_elapsed = self.fps_mark.elapsed();
    if mark_elapsed >= Duration::from_secs(1) {
      self.fps = self.fps_frames as f32 / mark_elapsed.as_secs_f32();
      self.fps_frames = 0;
      self.fps_mark = Instant::now();
    }
    if paused && step_f == 0 && step_i == 0 {
      self.fps = 0.0;
    }
    if let Ok(mut snap) = self.shared.snap.try_lock() {
      let pc = self.emu.cpu_regs().pc();
      if pc != self.trace[0] {
        self.trace.rotate_right(1);
        self.trace[0] = pc;
      }
      *snap = dbg::snapshot(&mut self.emu, self.frame, self.trace);
      snap.fps = self.fps;
    }

    if produced {
      if let Some(window) = &self.window {
        window.request_redraw();
      }
    } else {
      // Nothing produced (paused / frame not due / queue full): yield
      // briefly instead of spinning. Self-driven: never wait on the OS
      // for the next wakeup (with ControlFlow::Wait the loop only
      // advances on window events). Unconditional: turbo always produces
      // while unpaused (it takes effect on resume when paused), so this
      // branch is only reachable when nothing advanced — including
      // paused-with-turbo-armed, which used to spin at 100% CPU on a
      // frozen screen.
      std::thread::sleep(Duration::from_millis(1));
    }
    elwt.set_control_flow(winit::event_loop::ControlFlow::Poll);
  }

  fn exiting(&mut self, _elwt: &ActiveEventLoop) {
    platform::save_battery(&self.emu, &self.rom_path);
  }
}

fn main() {
  let rom_path = std::env::args()
    .nth(1)
    .unwrap_or_else(|| panic!("Usage: tui <rom>"));
  // Whichever thread panics, leave the terminal usable.
  let default_hook = std::panic::take_hook();
  std::panic::set_hook(Box::new(move |info| {
    ratatui::restore();
    default_hook(info);
  }));

  let shared = Arc::new(Shared::new());
  let tui_shared = shared.clone();
  let tui_handle = std::thread::spawn(move || tui_thread(tui_shared));

  let mut app = DbgApp {
    emu: platform::boot(&rom_path),
    rom_path,
    shared: shared.clone(),
    audio: AudioOut::try_new(),
    window: None,
    pixels: None,
    held: [false; 8],
    frame: 0,
    shots: 0,
    shot: vec![0u8; 160 * 144 * 3],
    trace: [0u16; 8],
    turbo_applied: false,
    fps_frames: 0,
    fps_mark: Instant::now(),
    fps: 0.0,
    wall_acc: Duration::ZERO,
    wall_last: Instant::now(),
    mods: Modifiers::default(),
  };
  if app.audio.is_none() {
    eprintln!("(no audio output device; running silent)");
  }
  EventLoop::new()
    .expect("event loop must start")
    .run_app(&mut app)
    .expect("event loop must run");

  // Event loop ended here (window closed / Esc / TUI quit): wrap up the
  // terminal side, then join it before printing anything else.
  shared.ctl.lock().expect("control lock must not fail").quit = true;
  tui_handle.join().expect("tui thread must not fail");
}
