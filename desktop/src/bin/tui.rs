//! Interactive debugger TUI: playable frontend plus live internals.
//!
//! Usage: tui <rom>
//! Left: framebuffer (half-block pixels). Right: CPU registers,
//! disassembly at PC, PPU registers, BG/OBJ palettes, stack.
//! Game keys: arrows, Z = A, X = B, Enter = Start, Space = Select.
//! Debugger keys: P = run/pause, N = step one frame, S = step one
//! instruction, F12 = screenshot (`screenshots/tui-NNNN.png`), Q = quit.
//! Audio is muted (debuggers run silent); battery saves on exit like
//! `play`. Needs roughly 210x76 cells; smaller terminals get a hint.

use std::io;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;
use spelpojk::instr::Instruction;
use spelpojk::{Button, Engine};
use spelpojk_desktop::{platform, png};

/// One frame = 154 lines x 456 T-cycles, paced to ~60 fps while running.
const FRAME_CYCLES: u64 = 154 * 456;
const FPS_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / 60);

/// Game buttons by crossterm key (held state sampled per tick).
fn game_button(code: KeyCode) -> Option<Button> {
  match code {
    KeyCode::Right => Some(Button::Right),
    KeyCode::Left => Some(Button::Left),
    KeyCode::Up => Some(Button::Up),
    KeyCode::Down => Some(Button::Down),
    KeyCode::Char('z' | 'Z') => Some(Button::A),
    KeyCode::Char('x' | 'X') => Some(Button::B),
    KeyCode::Enter => Some(Button::Start),
    KeyCode::Char(' ') => Some(Button::Select),
    _ => None,
  }
}

struct Dbg {
  emu: Engine,
  running: bool,
  frame: u64,
  held: [bool; 8],
  msg: String,
  shots: u32,
}

impl Dbg {
  /// Push held game-button state into the core before each tick.
  fn feed_input(&mut self) {
    for b in [
      Button::Right,
      Button::Left,
      Button::Up,
      Button::Down,
      Button::A,
      Button::B,
      Button::Select,
      Button::Start,
    ] {
      self.emu.set_button_pressed(b, self.held[b as usize]);
    }
  }

  fn step_frame(&mut self) {
    let start = Instant::now();
    self.feed_input();
    self.emu.tick_cycles(FRAME_CYCLES);
    // Silent debugger: drain so APU memory stays bounded.
    let _ = self.emu.take_audio();
    self.frame += 1;
    if start.elapsed() < FPS_INTERVAL {
      std::thread::sleep(FPS_INTERVAL - start.elapsed());
    }
  }

  fn step_instruction(&mut self) {
    self.feed_input();
    // Fewer cycles than any instruction costs: exactly one runs.
    self.emu.tick_cycles(1);
    let _ = self.emu.take_audio();
  }

  fn screenshot(&mut self) {
    std::fs::create_dir_all("screenshots").ok();
    let mut rgb = vec![0u8; 160 * 144 * 3];
    for (i, pixel) in self.emu.framebuffer().pixels.iter().enumerate() {
      let expand = |c: u16| (((c << 3) | (c >> 2)) & 0xFF) as u8;
      rgb[i * 3] = expand(pixel & 0x1F);
      rgb[i * 3 + 1] = expand((pixel >> 5) & 0x1F);
      rgb[i * 3 + 2] = expand((pixel >> 10) & 0x1F);
    }
    let path = format!("screenshots/tui-{:04}.png", self.shots);
    match png::write_png(&path, 160, 144, &rgb) {
      Ok(()) => self.msg = format!("wrote {path}"),
      Err(e) => self.msg = format!("screenshot failed: {e}"),
    }
    self.shots += 1;
  }
}

/// BGR555 word to ratatui RGB.
fn rgb555(pixel: u16) -> Color {
  let expand = |c: u16| (((c << 3) | (c >> 2)) & 0xFF) as u8;
  Color::Rgb(
    expand(pixel & 0x1F),
    expand((pixel >> 5) & 0x1F),
    expand((pixel >> 10) & 0x1F),
  )
}

/// Framebuffer as 72 half-block text lines (160 cells each).
fn fb_lines(emu: &Engine) -> Vec<Line<'static>> {
  let px = &emu.framebuffer().pixels;
  let mut lines = Vec::with_capacity(72);
  for y in 0..72 {
    let mut spans = Vec::with_capacity(160);
    for x in 0..160 {
      let top = px[(y * 2) * 160 + x];
      let bot = px[(y * 2 + 1) * 160 + x];
      spans.push(Span::styled(
        "▀",
        Style::new().fg(rgb555(top)).bg(rgb555(bot)),
      ));
    }
    lines.push(Line::from(spans));
  }
  lines
}

/// Up to `max` disassembled instructions from the live address space
/// (bank-correct: bus reads go through the mapper).
fn disasm_lines(emu: &mut Engine, max: usize) -> Vec<Line<'static>> {
  let mut lines = Vec::with_capacity(max);
  let mut pc = emu.cpu_regs().pc;
  for _ in 0..max {
    let op = emu.read(pc);
    let o1 = emu.read(pc.wrapping_add(1));
    let o2 = emu.read(pc.wrapping_add(2));
    let instr = Instruction::decode(op, [o1, o2]);
    lines.push(Line::from(format!("{pc:04X} {op:02X} {o1:02X} {o2:02X}  {instr}")));
    pc = pc.wrapping_add(u16::from(instr.size()));
  }
  lines
}

/// CGB palette RAM via index/data regs (index saved + restored, so the
/// dump has no side effects on game transfers).
fn palette_lines(emu: &mut Engine) -> Vec<Line<'static>> {
  let mut lines = Vec::with_capacity(16);
  for (name, idx_reg, data_reg) in
    [("B", 0xFF68u16, 0xFF69u16), ("O", 0xFF6Au16, 0xFF6Bu16)]
  {
    let saved = emu.read(idx_reg);
    emu.write(idx_reg, 0x80); // auto-increment from palette 0
    let mut raw = [0u8; 64];
    for b in raw.iter_mut() {
      *b = emu.read(data_reg);
    }
    emu.write(idx_reg, saved);
    for pal in 0..8 {
      let mut spans = vec![Span::from(format!("{name}{pal} "))];
      for c in 0..4 {
        let lo = raw[pal * 8 + c * 2];
        let hi = raw[pal * 8 + c * 2 + 1];
        let w = u16::from_le_bytes([lo, hi]);
        spans.push(Span::styled("  ", Style::new().bg(rgb555(w))));
      }
      lines.push(Line::from(spans));
    }
  }
  lines
}

fn side_lines(dbg: &mut Dbg) -> Vec<Line<'static>> {
  let r = dbg.emu.cpu_regs();
  let mut lines = vec![
    Line::from(format!(
      "PC {:04X}  SP {:04X}  {} {}",
      r.pc,
      r.sp,
      if r.ime { "IME" } else { "---" },
      if r.halt { "HALT" } else { "    " },
    )),
    Line::from(format!(
      "A {:02X} F {:02X}  B {:02X} C {:02X}  D {:02X} E {:02X}  H {:02X} L {:02X}",
      r.a, r.f, r.b, r.c, r.d, r.e, r.h, r.l,
    )),
    Line::from(""),
  ];
  lines.extend(disasm_lines(&mut dbg.emu, 10));
  lines.push(Line::from(""));
  let mut reg = |a: u16| dbg.emu.read(a);
  lines.push(Line::from(format!(
    "LCDC {:02X} STAT {:02X} LY {:02X} LYC {:02X}",
    reg(0xFF40),
    reg(0xFF41),
    reg(0xFF44),
    reg(0xFF45),
  )));
  lines.push(Line::from(format!(
    "SCY {:02X} SCX {:02X} WY {:02X} WX {:02X} VBK {:02X}",
    reg(0xFF42),
    reg(0xFF43),
    reg(0xFF4A),
    reg(0xFF4B),
    reg(0xFF4F),
  )));
  lines.push(Line::from(format!(
    "BGP {:02X} OBP0 {:02X} OBP1 {:02X} IE {:02X} IF {:02X}",
    reg(0xFF47),
    reg(0xFF48),
    reg(0xFF49),
    reg(0xFFFF),
    reg(0xFF0F),
  )));
  lines.push(Line::from(""));
  lines.extend(palette_lines(&mut dbg.emu));
  lines.push(Line::from(""));
  lines.push(Line::from(format!("stack @SP {:04X}:", r.sp)));
  for row in 0..4 {
    let mut bytes = String::new();
    for i in 0..8 {
      bytes += &format!(" {:02X}", dbg.emu.read(r.sp.wrapping_add(row * 8 + i)));
    }
    lines.push(Line::from(bytes));
  }
  lines
}

fn render(frame: &mut Frame, dbg: &mut Dbg) {
  let area = frame.area();
  if area.width < 208 || area.height < 76 {
    frame.render_widget(
      Paragraph::new(
        "terminal too small for the debugger (need ~208x76); \
         enlarge the window or shrink the font",
      ),
      area,
    );
    return;
  }
  let cols = Layout::default()
    .direction(Direction::Horizontal)
    .constraints([Constraint::Length(162), Constraint::Min(44)])
    .split(area);
  let status = Layout::default()
    .direction(Direction::Vertical)
    .constraints([Constraint::Min(1), Constraint::Length(1)])
    .split(cols[0]);
  frame.render_widget(
    Paragraph::new(fb_lines(&dbg.emu))
      .block(Block::default().borders(Borders::ALL).title("framebuffer")),
    status[0],
  );
  let state = if dbg.running { "RUN" } else { "HALT" };
  frame.render_widget(
    Paragraph::new(format!(
      "{state} frame {} | P run/pause N frame S instr F12 shot Q quit | arrows/Z/X/Enter/Space play | {}",
      dbg.frame, dbg.msg,
    )),
    status[1],
  );
  let side = Layout::default()
    .direction(Direction::Vertical)
    .constraints([Constraint::Min(1)])
    .split(cols[1]);
  frame.render_widget(
    Paragraph::new(side_lines(dbg))
      .block(Block::default().borders(Borders::ALL).title("cpu/ppu")),
    side[0],
  );
}

fn main() -> io::Result<()> {
  let rom_path = std::env::args()
    .nth(1)
    .unwrap_or_else(|| panic!("Usage: tui <rom>"));
  // Restore the terminal even on panic (raw mode would garble the shell).
  let default_hook = std::panic::take_hook();
  std::panic::set_hook(Box::new(move |info| {
    ratatui::restore();
    default_hook(info);
  }));

  let mut dbg = Dbg {
    emu: platform::boot(&rom_path),
    running: true,
    frame: 0,
    held: [false; 8],
    msg: String::new(),
    shots: 0,
  };

  let mut terminal = ratatui::init();
  let result = (|| -> io::Result<()> {
    loop {
      // Poll briefly while running (frame pacing sets the rhythm),
      // longer while paused (idle redraws stay cheap).
      let timeout = if dbg.running {
        Duration::from_millis(2)
      } else {
        Duration::from_millis(100)
      };
      if event::poll(timeout)? {
        if let Event::Key(key) = event::read()? {
          let pressed = key.kind != KeyEventKind::Release;
          if let Some(b) = game_button(key.code) {
            dbg.held[b as usize] = pressed;
          } else if key.kind == KeyEventKind::Press {
            match key.code {
              KeyCode::Char('p' | 'P') => dbg.running = !dbg.running,
              KeyCode::Char('n' | 'N') => {
                dbg.running = false;
                dbg.step_frame();
              }
              KeyCode::Char('s' | 'S') => {
                dbg.running = false;
                dbg.step_instruction();
              }
              KeyCode::F(12) => dbg.screenshot(),
              KeyCode::Char('q' | 'Q') | KeyCode::Esc => break,
              _ => {}
            }
          }
        }
      }
      if dbg.running {
        dbg.step_frame();
      }
      terminal.draw(|f| render(f, &mut dbg))?;
    }
    Ok(())
  })();
  ratatui::restore();
  platform::save_battery(&dbg.emu, &rom_path);
  result
}
