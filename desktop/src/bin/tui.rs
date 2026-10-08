//! Interactive debugger: minifb video window plus a terminal pane
//! with live internals.
//!
//! Usage: tui <rom>
//! Video runs in its own window (arrows, Z = A, X = B, Enter = Start,
//! Space = Select, Esc = quit, like `play`); the terminal shows CPU
//! registers, disassembly at PC, PPU registers, palettes, and stack.
//! Terminal keys: P = run/pause, N = step one frame, S = step one
//! instruction, F12 = screenshot (`screenshots/tui-NNNN.png`), Q = quit.
//! The terminal only renders text, so a normal 80-column window is
//! plenty; emulation pace never waits on terminal redraws. Silent
//! (debuggers run muted); battery saves on exit.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use minifb::{Key, Scale, Window, WindowOptions};
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;
use spelpojk::Button;
use spelpojk_desktop::dbg::{self, Control, Shared};
use spelpojk_desktop::{platform, png};

/// One frame = 154 lines x 456 T-cycles, paced to ~60 fps while running.
const FRAME_CYCLES: u64 = 154 * 456;
const FPS_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / 60);

/// BGR555 word to terminal RGB.
fn rgb555(pixel: u16) -> Color {
  let expand = |c: u16| (((c << 3) | (c >> 2)) & 0xFF) as u8;
  Color::Rgb(
    expand(pixel & 0x1F),
    expand((pixel >> 5) & 0x1F),
    expand((pixel >> 10) & 0x1F),
  )
}

fn render(frame: &mut Frame, shared: &Shared) {
  let area = frame.area();
  let snap = shared.snap.lock().expect("snapshot lock must not fail");
  let ctl = shared.ctl.lock().expect("control lock must not fail");
  let msg = shared.msg.lock().expect("status lock must not fail");
  if area.width < 64 || area.height < 34 {
    frame
      .render_widget(Paragraph::new("terminal too small (want ~64x34)"), area);
    return;
  }
  let mut lines: Vec<Line> = Vec::new();
  match snap.regs {
    Some(r) => {
      lines.push(Line::from(format!(
        "PC {:04X}  SP {:04X}  {} {}",
        r.pc,
        r.sp,
        if r.ime { "IME" } else { "---" },
        if r.halt { "HALT" } else { "    " },
      )));
      lines.push(Line::from(format!(
        "A {:02X} F {:02X}  B {:02X} C {:02X}  D {:02X} E {:02X}  H {:02X} L {:02X}",
        r.a, r.f, r.b, r.c, r.d, r.e, r.h, r.l,
      )));
    }
    None => lines.push(Line::from("...")),
  }
  lines.push(Line::from(""));
  lines.extend(snap.disasm.iter().cloned().map(Line::from));
  lines.push(Line::from(""));
  let p = snap.ppu;
  lines.push(Line::from(format!(
    "LCDC {:02X} STAT {:02X} LY {:02X} LYC {:02X}",
    p.lcdc, p.stat, p.ly, p.lyc,
  )));
  lines.push(Line::from(format!(
    "SCY {:02X} SCX {:02X} WY {:02X} WX {:02X} VBK {:02X}",
    p.scy, p.scx, p.wy, p.wx, p.vbk,
  )));
  lines.push(Line::from(format!(
    "BGP {:02X} OBP0 {:02X} OBP1 {:02X} IE {:02X} IF {:02X}",
    p.bgp, p.obp0, p.obp1, p.ie, p.iff,
  )));
  lines.push(Line::from(""));
  for (name, bank) in [("B", snap.bg_pal), ("O", snap.obj_pal)] {
    for (i, pal) in bank.iter().enumerate() {
      let mut spans = vec![Span::from(format!("{name}{i} "))];
      for w in pal {
        spans.push(Span::styled("  ", Style::new().bg(rgb555(*w))));
      }
      lines.push(Line::from(spans));
    }
  }
  lines.push(Line::from(""));
  lines.push(Line::from(format!("stack @SP {:04X}:", snap.sp)));
  for row in 0..4 {
    lines.push(Line::from(
      snap.stack[row * 8..row * 8 + 8]
        .iter()
        .map(|b| format!(" {b:02X}"))
        .collect::<String>(),
    ));
  }
  lines.push(Line::from(""));
  let state = if ctl.paused { "PAUSED" } else { "RUN" };
  lines.push(Line::from(format!(
    "{state} frame {} | P pause N frame S instr F12 shot Q quit | {msg}",
    snap.frame,
  )));
  let rows = Layout::default()
    .direction(Direction::Vertical)
    .constraints([Constraint::Min(1)])
    .split(area);
  frame.render_widget(
    Paragraph::new(lines)
      .block(Block::default().borders(Borders::ALL).title("spelpojk dbg")),
    rows[0],
  );
}

/// Terminal side: renders snapshots, forwards keys to [`Control`].
/// Returns when quit is requested or the emu thread is done.
fn tui_thread(shared: Arc<Shared>) {
  let mut terminal = ratatui::init();
  loop {
    if event::poll(Duration::from_millis(100)).unwrap_or(false) {
      if let Ok(Event::Key(key)) = event::read() {
        let mut ctl: std::sync::MutexGuard<Control> =
          shared.ctl.lock().expect("control lock must not fail");
        if key.kind == KeyEventKind::Press {
          match key.code {
            KeyCode::Char('p' | 'P') => ctl.paused = !ctl.paused,
            KeyCode::Char('n' | 'N') => {
              ctl.paused = true;
              ctl.step_frames += 1;
            }
            KeyCode::Char('s' | 'S') => {
              ctl.paused = true;
              ctl.step_instrs += 1;
            }
            KeyCode::F(12) => ctl.screenshot = true,
            KeyCode::Char('q' | 'Q') => ctl.quit = true,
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

/// BGR555 pixel to 0x00RRGGBB (same expansion as `play`).
fn to_rgb(pixel: u16) -> u32 {
  let r = u32::from(pixel & 0x1F);
  let g = u32::from((pixel >> 5) & 0x1F);
  let b = u32::from((pixel >> 10) & 0x1F);
  let expand = |c: u32| (c << 3) | (c >> 2);
  (expand(r) << 16) | (expand(g) << 8) | expand(b)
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

  // Emulation + video stay on the main thread (minifb requires it).
  let mut emu = platform::boot(&rom_path);
  let mut window = Window::new(
    "spelpojk dbg",
    160,
    144,
    WindowOptions {
      scale: Scale::X4,
      ..WindowOptions::default()
    },
  )
  .expect("failed to open window");
  let mut buffer = vec![0u32; 160 * 144];
  let keys = [
    (Key::Right, Button::Right),
    (Key::Left, Button::Left),
    (Key::Up, Button::Up),
    (Key::Down, Button::Down),
    (Key::Z, Button::A),
    (Key::X, Button::B),
    (Key::Enter, Button::Start),
    (Key::Space, Button::Select),
  ];
  let mut frame = 0u64;
  let mut shots = 0u32;
  let mut rgb = vec![0u8; 160 * 144 * 3];

  loop {
    // Control snapshot, taken once per iteration so a pause quirk
    // can't wedge the loop between lock and action.
    let (paused, step_f, step_i, shot, quit) = {
      let mut ctl = shared.ctl.lock().expect("control lock must not fail");
      let out = (
        ctl.paused,
        ctl.step_frames,
        ctl.step_instrs,
        ctl.screenshot,
        ctl.quit,
      );
      ctl.step_frames = 0;
      ctl.step_instrs = 0;
      ctl.screenshot = false;
      out
    };
    if quit || !window.is_open() {
      shared.ctl.lock().expect("control lock must not fail").quit = true;
      break;
    }
    for (key, button) in &keys {
      emu.set_button_pressed(*button, window.is_key_down(*key));
    }
    // Esc in the video window quits like `play`.
    if window.is_key_down(Key::Escape) {
      shared.ctl.lock().expect("control lock must not fail").quit = true;
      break;
    }

    let frame_start = Instant::now();
    if !paused || step_f > 0 {
      emu.tick_cycles(FRAME_CYCLES);
      let _ = emu.take_audio(); // silent debugger: drain to bound memory
      frame += 1;
    } else if step_i > 0 {
      for _ in 0..step_i {
        emu.tick_cycles(1); // shorter than any instruction: exactly one runs
      }
      let _ = emu.take_audio();
    }

    if shot {
      std::fs::create_dir_all("screenshots").ok();
      for (i, pixel) in emu.framebuffer().pixels.iter().enumerate() {
        let p = to_rgb(*pixel);
        rgb[i * 3] = (p >> 16) as u8;
        rgb[i * 3 + 1] = (p >> 8) as u8;
        rgb[i * 3 + 2] = p as u8;
      }
      let path = format!("screenshots/tui-{shots:04}.png");
      let mut msg = shared.msg.lock().expect("status lock must not fail");
      match png::write_png(&path, 160, 144, &rgb) {
        Ok(()) => *msg = format!("wrote {path}"),
        Err(e) => *msg = format!("screenshot failed: {e}"),
      }
      shots += 1;
    }

    // Publish for the TUI; skip (don't block) if it is mid-render.
    if let Ok(mut snap) = shared.snap.try_lock() {
      *snap = dbg::snapshot(&mut emu, frame);
    }

    for (i, pixel) in emu.framebuffer().pixels.iter().enumerate() {
      buffer[i] = to_rgb(*pixel);
    }
    if window.update_with_buffer(&buffer, 160, 144).is_err() {
      break;
    }

    let elapsed = frame_start.elapsed();
    if elapsed < FPS_INTERVAL {
      std::thread::sleep(FPS_INTERVAL - elapsed);
    }
  }

  // Tell the TUI to wrap up (window closed from this side), then join
  // it so the terminal is restored before we print anything else.
  shared.ctl.lock().expect("control lock must not fail").quit = true;
  tui_handle.join().expect("tui thread must not fail");
  platform::save_battery(&emu, &rom_path);
}
