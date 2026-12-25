//! `spelpojk-mcp` — a headless MCP server that drives the `spelpojk-core` Game Boy core.
//!
//! It exposes a deterministic, frame-addressable tool set to an AI agent so it
//! can play games and hunt bugs:
//!
//! - `start_game`    — load a ROM into a named session (opens or replaces it)
//! - `reset`         — cold-boot the session's ROM again
//! - `info`          — system mode, frame counter, mapper state, magic breakpoints
//! - `input`         — play a schedule of button presses and waits, as lanes
//!   of actions. The only tool that advances the emulator. Optionally stops
//!   early at a PC, a magic breakpoint, or a memory condition, verifies a
//!   memory condition per action, and captures a PNG per frame
//! - `screenshot`    — capture the last completed frame to a temp-dir PNG, return its path
//! - `read_memory`   — peek a range of the address space (bus-routed: WRAM,
//!   VRAM, OAM, palettes, cartridge RAM all readable here)
//! - `write_memory`  — poke bytes through the bus
//! - `serial`        — drain the serial output queue (test ROMs report here)
//! - `save_state`    — snapshot internal state into a numbered slot (0-9)
//! - `load_state`    — restore a slot
//! - `list_states`   — list filled slots
//! - `dump`          — dump CPU registers (debugging)
//! - `list_sessions` — list open sessions
//! - `close_session` — drop a session's engine and ROM
//!
//! Several games run at once: every tool takes an optional `session` name
//! (omitted = "default"), and each session has its own engine and ROM.
//! Sessions are opened by `start_game` and closed by `close_session`.
//! Save states and the battery file sit beside the ROM, named with the
//! session's scope (default `agent`): `<rom>-agent.ss0` to `.ss9`, and
//! `<rom>-agent.sav`. They outlive the server process, and stay apart from the
//! desktop player's `<rom>.sav`.
//!
//! The engine is frame-driven: one frame is 154 lines x 456 T-cycles = 70224
//! cycles, which at the 4.19 MHz DMG clock is ~16.7 ms (59.7 Hz). Only `input`
//! runs frames. It applies each frame's buttons at the frame boundary, and
//! releases everything when the call returns, so no button stays held between
//! calls. Stepping uses `tick_to_vblank`, so a "frame" is a true frame boundary
//! even in CGB double-speed mode.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use rmcp::{
  ServerHandler,
  handler::server::wrapper::{Json, Parameters},
  schemars::JsonSchema,
  serde::Serialize,
  serve_server, tool, tool_handler, tool_router,
};
use serde::Deserialize;
use spelpojk_core::{Button, Engine, SaveState};

const FRAME_CYCLES: u64 = 154 * 456;
/// `tick_to_vblank` budget per frame. Generous: a frame is `FRAME_CYCLES` at
/// single speed, and the loop breaks at the vblank boundary anyway.
const VBLANK_BUDGET: u64 = 2 * FRAME_CYCLES;
/// Longest run one `input` call may ask for: 10,000 frames, about 2 min 47 s of
/// game time. Longer runs are split across calls.
const MAX_FRAMES_PER_CALL: u32 = 10_000;
/// Max bytes a single `read_memory`/`write_memory` call may touch.
const MAX_MEMORY_OPS: usize = 0x400;
/// Session used when a call omits `session`. Single-game callers all land here.
const DEFAULT_SESSION: &str = "default";
/// Max concurrently open sessions. `start_game` refuses past this instead of
/// evicting, so an agent never loses a game it is still driving.
const MAX_SESSIONS: usize = 8;
/// Save-state slots, `0..SLOTS`. Each is a file beside the ROM: `<rom>-<scope>.ss<n>`.
const SLOTS: u8 = 10;
/// Largest ROM `start_game` will read: 512 banks of 16 KiB, the biggest Game
/// Boy cartridge. The web player applies the same limit to a ROM in a ZIP.
const MAX_ROM_BYTES: u64 = 8 * 1024 * 1024;

/// An internal failure, such as I/O or encoding a result. Not the caller's fault.
fn err(msg: impl std::fmt::Display) -> rmcp::ErrorData {
  rmcp::ErrorData::internal_error(msg.to_string(), None)
}

/// A bad argument: a value outside the schema or the server's limits, or a
/// name that does not exist. The caller can fix it and retry.
fn invalid(msg: impl std::fmt::Display) -> rmcp::ErrorData {
  rmcp::ErrorData::invalid_params(msg.to_string(), None)
}

/// BGR555 word -> 8-bit RGB, expanding each 5-bit channel the same way the
/// desktop frontend does (`c<<3 | c>>2` maps 0..31 onto 0..255 roundly).
fn bgr555_to_rgb(pixel: u16) -> [u8; 3] {
  let r = (pixel & 0x1F) as u8;
  let g = ((pixel >> 5) & 0x1F) as u8;
  let b = ((pixel >> 10) & 0x1F) as u8;
  let expand = |c: u8| (c << 3) | (c >> 2);
  [expand(r), expand(g), expand(b)]
}

/// Failure to encode a frame as PNG.
#[derive(Debug, thiserror::Error)]
enum PngError {
  #[error("framebuffer has {got} pixels, expected {expected}")]
  Pixels { got: usize, expected: usize },
  #[error("png header: {0}")]
  Header(png::EncodingError),
  #[error("png data: {0}")]
  Data(png::EncodingError),
}

/// Convert a framebuffer to raw PNG bytes (160x144, 8-bit RGB). Returns an
/// error only if the pixel buffer is the wrong length (should never happen).
fn framebuffer_to_png(fb_pixels: &[u16]) -> Result<Vec<u8>, PngError> {
  if fb_pixels.len() != 160 * 144 {
    return Err(PngError::Pixels {
      got: fb_pixels.len(),
      expected: 160 * 144,
    });
  }
  let mut rgb = Vec::with_capacity(160 * 144 * 3);
  for &pixel in fb_pixels {
    rgb.extend_from_slice(&bgr555_to_rgb(pixel));
  }
  let mut out = Vec::new();
  {
    let mut encoder = png::Encoder::new(&mut out, 160, 144);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(PngError::Header)?;
    writer.write_image_data(&rgb).map_err(PngError::Data)?;
  }
  Ok(out)
}

/// Every button, in the core's `Button` discriminant order. Index `i` is the
/// bit `1 << i` in a held mask, and `ALL_BUTTONS[i] as u8 == i`.
const ALL_BUTTONS: [Button; 8] = [
  Button::Right,
  Button::Left,
  Button::Up,
  Button::Down,
  Button::A,
  Button::B,
  Button::Select,
  Button::Start,
];

/// Maximum actions across all lanes of one `input` call.
const MAX_ACTIONS: usize = 256;

/// The spelling a button has in the schema, in results and in errors.
fn button_name(button: Button) -> &'static str {
  match button {
    Button::Right => "Right",
    Button::Left => "Left",
    Button::Up => "Up",
    Button::Down => "Down",
    Button::A => "A",
    Button::B => "B",
    Button::Select => "Select",
    Button::Start => "Start",
  }
}

/// A schedule that cannot run. Each variant names where the problem is.
#[derive(Debug, thiserror::Error)]
enum ScheduleError {
  #[error("actions must have at least one lane")]
  NoLanes,
  #[error("lane {lane} is empty; give it at least one action")]
  EmptyLane { lane: usize },
  #[error("actions[{lane}][{action}]: frames must be at least 1")]
  ZeroFrames { lane: usize, action: usize },
  #[error(
    "actions[{lane}][{action}] presses {button} straight after {button} in the same lane, so the game sees one press; put a wait such as {{\"frames\": 1}} between them"
  )]
  SameButtonAdjacent {
    lane: usize,
    action: usize,
    button: &'static str,
  },
  #[error(
    "a lane runs {frames} frames; at most {MAX_FRAMES_PER_CALL} per call, so split the schedule across calls"
  )]
  TooLong { frames: u64 },
  #[error("the schedule has {count} actions; at most {MAX_ACTIONS} per call")]
  TooManyActions { count: usize },
  #[error("until: magic must be true (false would never stop the run)")]
  MagicFalse,
  #[error("until: {problem}")]
  BadUntil { problem: String },
  #[error("actions[{lane}][{action}].verify: {problem}")]
  BadVerify {
    lane: usize,
    action: usize,
    problem: String,
  },
}

/// An action after validation: the button it holds, if any, and its length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Resolved {
  button: Option<Button>,
  frames: u32,
}

/// A validated schedule, ready to run: the buttons held on each frame, plus
/// one span record per action for the `verify` checks.
#[derive(Debug, PartialEq, Eq)]
struct Plan {
  /// Buttons held on each frame of the schedule, as a mask: bit `i` is
  /// `ALL_BUTTONS[i]`. The schedule's duration is this vector's length.
  masks: Vec<u8>,
  /// One entry per action, lane-major and in action order: the frame range
  /// the action covers and the condition it verifies, if any.
  spans: Vec<Span>,
}

/// The frames one action occupies: `start` inclusive, `end` inclusive.
#[derive(Debug, PartialEq, Eq)]
struct Span {
  lane: usize,
  action: usize,
  /// Both bounded by the per-call frame cap, so they fit a u32.
  start: u32,
  end: u32,
  verify: Option<Memory>,
}

/// Validate a schedule and paint it onto a per-frame mask. Pure: nothing runs.
// The span bounds below narrow lane totals that the cap check just proved
// are <= MAX_FRAMES_PER_CALL, so the casts cannot truncate.
#[allow(clippy::cast_possible_truncation)]
fn plan(actions: &[Vec<Action>]) -> Result<Plan, ScheduleError> {
  if actions.is_empty() {
    return Err(ScheduleError::NoLanes);
  }
  let count: usize = actions.iter().map(Vec::len).sum();
  if count > MAX_ACTIONS {
    return Err(ScheduleError::TooManyActions { count });
  }
  let mut lanes: Vec<Vec<Resolved>> = Vec::with_capacity(actions.len());
  let mut spans: Vec<Span> = Vec::new();
  for (lane_index, lane) in actions.iter().enumerate() {
    if lane.is_empty() {
      return Err(ScheduleError::EmptyLane { lane: lane_index });
    }
    let mut resolved = Vec::with_capacity(lane.len());
    let mut total = 0u64;
    // The previous action's button, when it was a press. A wait clears it.
    let mut previous: Option<ButtonName> = None;
    for (action_index, action) in lane.iter().enumerate() {
      if action.frames == 0 {
        return Err(ScheduleError::ZeroFrames {
          lane: lane_index,
          action: action_index,
        });
      }
      if let Some(verify) = action.verify {
        verify.check().map_err(|problem| ScheduleError::BadVerify {
          lane: lane_index,
          action: action_index,
          problem,
        })?;
      }
      if let (Some(button), Some(before)) = (action.button, previous)
        && button == before
      {
        return Err(ScheduleError::SameButtonAdjacent {
          lane: lane_index,
          action: action_index,
          button: button_name(button.button()),
        });
      }
      previous = action.button;
      // Bound the lane as it grows, so the span bounds below are always
      // small and in range: `total` never exceeds the cap.
      let end = total + u64::from(action.frames);
      if end > u64::from(MAX_FRAMES_PER_CALL) {
        return Err(ScheduleError::TooLong { frames: end });
      }
      resolved.push(Resolved {
        button: action.button.map(ButtonName::button),
        frames: action.frames,
      });
      spans.push(Span {
        lane: lane_index,
        action: action_index,
        // Bounded by the cap checked just above: the lane total cannot
        // exceed MAX_FRAMES_PER_CALL, so the narrowing is safe.
        start: total as u32,
        end: (end - 1) as u32,
        verify: action.verify,
      });
      total = end;
    }
    lanes.push(resolved);
  }

  // Paint each lane onto the frame mask from its own cursor. Lanes start
  // together at frame 0, so the schedule is as long as its longest lane.
  let duration = lanes
    .iter()
    .map(|lane| lane.iter().map(|a| a.frames as usize).sum::<usize>())
    .max()
    .unwrap_or(0);
  let mut masks = vec![0u8; duration];
  for lane in &lanes {
    let mut cursor = 0usize;
    for action in lane {
      let frames = action.frames as usize;
      if let Some(button) = action.button {
        let bit = 1u8 << (button as u8);
        for mask in &mut masks[cursor..cursor + frames] {
          *mask |= bit;
        }
      }
      cursor += frames;
    }
  }
  Ok(Plan { masks, spans })
}

/// Apply the buttons that differ between `held` and `want`. Only changed bits
/// reach the engine, so a held button raises no new joypad edge.
fn apply_buttons(engine: &mut Engine, held: u8, want: u8) {
  let changed = held ^ want;
  for (index, button) in ALL_BUTTONS.iter().enumerate() {
    let bit = 1u8 << index;
    if changed & bit != 0 {
      engine.set_button_pressed(*button, want & bit != 0);
    }
  }
}

/// Run one frame. Returns whether the engine completed it: with the LCD off no
/// vblank fires, so the frame is spent as cycles instead.
fn run_one_frame(engine: &mut Engine) -> bool {
  let completed_before = engine.frames_completed();
  // LCDC bit 7 is the LCD enable.
  if engine.read(0xFF40) & 0x80 != 0 {
    engine.tick_to_vblank(VBLANK_BUDGET);
  } else {
    engine.tick_cycles(FRAME_CYCLES);
  }
  engine.frames_completed() > completed_before
}

/// What running a plan did.
#[derive(Debug)]
struct Run {
  frames: u32,
  stopped_by: &'static str,
  lcd_off_frames: u32,
  /// The watched byte read after the last frame run. Present only when
  /// `until` was a memory condition.
  byte: Option<u8>,
  /// The first verified action whose condition failed.
  verify_failed: Option<VerifyFail>,
}

/// Run a plan on one engine. Before each frame the buttons for that frame are
/// applied; after it, `until` is checked and `capture` (if set) gets a PNG.
/// Anything still held is released at the end, so nothing stays down. That
/// holds on the error path too: a failed capture returns early from the loop,
/// and the release runs after it.
fn run_plan(
  engine: &mut Engine,
  plan: &Plan,
  until: Option<Until>,
  capture: Option<&Path>,
) -> Result<Run, rmcp::ErrorData> {
  let mut held = 0u8;
  let result = run_frames(engine, plan, until, capture, &mut held);
  apply_buttons(engine, held, 0);
  result
}

/// The frame loop of `run_plan`. `held` tracks the buttons down on the engine
/// and is updated as each frame's buttons are applied, so the caller can
/// release whatever is still down, even when this returns an error.
///
/// Memory conditions follow the timing contract: baselines are read before
/// the scope's first frame runs (before its buttons are applied), conditions
/// are sampled only at boundaries where the engine completed a frame, and a
/// `verify` decision is taken at the action's last frame. `until` is checked
/// before the verify stop, but a verify failure on the same boundary is still
/// reported alongside it.
// One cohesive frame loop: baselines, buttons, stepping, capture, sampling,
// and the stop checks all read the same per-frame state; splitting it would
// thread more state than it removes.
#[allow(clippy::too_many_lines)]
fn run_frames(
  engine: &mut Engine,
  plan: &Plan,
  until: Option<Until>,
  capture: Option<&Path>,
  held: &mut u8,
) -> Result<Run, rmcp::ErrorData> {
  let magic_base = engine.debug_magic_breakpoints();
  let mut lcd_off_frames = 0u32;
  let mut frames = 0u32;
  let mut stopped_by = "end";
  let until_memory = match until {
    Some(Until::Memory(memory)) => Some(memory),
    _ => None,
  };
  // Baseline for a memory `until`, read before frame 0 and its buttons.
  let until_baseline = until_memory.map(|m| engine.read(m.address));
  let mut until_last = until_baseline;
  let mut until_run = 0u32;
  // Per-span settle state: baseline and last byte, seeded at the span's first
  // frame, and the equal-run counter for `stable`.
  let mut span_baseline: Vec<Option<u8>> = vec![None; plan.spans.len()];
  let mut span_last: Vec<u8> = vec![0; plan.spans.len()];
  let mut span_run: Vec<u32> = vec![0; plan.spans.len()];
  // A span is decided once, at its last frame (or the first completed
  // boundary after it). Without this flag the decision guard stays true for
  // every later frame, and a verify that passed would be re-decided — and
  // could fail retroactively — once a later action moves its byte.
  let mut span_decided: Vec<bool> = vec![false; plan.spans.len()];
  let mut verify_failed: Option<VerifyFail> = None;
  for (frame, &want) in (0u32..).zip(&plan.masks) {
    // Span baselines and settle seeds are read before this frame's buttons.
    for (index, span) in plan.spans.iter().enumerate() {
      let Some(memory) = span.verify else { continue };
      if span.start != frame {
        continue;
      }
      let byte = engine.read(memory.address);
      span_baseline[index] = Some(byte);
      span_last[index] = byte;
      span_run[index] = 0;
    }
    apply_buttons(engine, *held, want);
    *held = want;
    // Only a frame the engine completed is a valid sampling boundary: with
    // the LCD off the game is frozen and the next frame starts "on" but never
    // reaches vblank, so its boundary read lands at an arbitrary point.
    let completed = run_one_frame(engine);
    frames += 1;
    if !completed {
      lcd_off_frames += 1;
    }
    if let Some(dir) = capture {
      let png = framebuffer_to_png(engine.completed_frame()).map_err(err)?;
      let path = dir.join(format!("frame-{frame:04}.png"));
      std::fs::write(&path, &png)
        .map_err(|e| err(format!("write {}: {e}", path.display())))?;
    }
    if completed {
      for (index, span) in plan.spans.iter().enumerate() {
        let Some(memory) = span.verify else { continue };
        if span_decided[index] || frame < span.start {
          continue;
        }
        let byte = engine.read(memory.address);
        if memory.op == MemoryOp::Stable {
          if byte == span_last[index] {
            span_run[index] += 1;
          } else {
            span_run[index] = 0;
            span_last[index] = byte;
          }
        }
        // The decision is taken at the span's last frame; a span whose last
        // frame did not complete defers to the first completed one after.
        // Either way the span is decided once and never sampled again.
        if frame >= span.end {
          let met = match memory.op {
            MemoryOp::Eq => byte == memory.value.unwrap_or(0),
            MemoryOp::Ne => byte != memory.value.unwrap_or(0),
            MemoryOp::Changed => span_baseline[index] != Some(byte),
            MemoryOp::Stable => {
              span_run[index] >= u32::from(memory.frames.unwrap_or(0))
            }
          };
          if !met && verify_failed.is_none() {
            verify_failed = Some(VerifyFail {
              lane: span.lane,
              action: span.action,
              observed: byte,
              baseline: span_baseline[index].unwrap_or(0),
            });
          }
          span_decided[index] = true;
        }
      }
      if let Some(memory) = until_memory {
        let byte = engine.read(memory.address);
        let met = match memory.op {
          MemoryOp::Eq => byte == memory.value.unwrap_or(0),
          MemoryOp::Ne => byte != memory.value.unwrap_or(0),
          MemoryOp::Changed => until_baseline != Some(byte),
          MemoryOp::Stable => {
            match until_last {
              Some(last) if last == byte => until_run += 1,
              _ => {
                until_run = 0;
                until_last = Some(byte);
              }
            }
            until_run >= u32::from(memory.frames.unwrap_or(0))
          }
        };
        if met {
          stopped_by = "memory";
          break;
        }
      }
    }
    match until {
      Some(Until::Pc { pc }) if engine.cpu_regs().pc() == pc => {
        stopped_by = "pc";
        break;
      }
      Some(Until::Magic) if engine.debug_magic_breakpoints() > magic_base => {
        stopped_by = "magic";
        break;
      }
      _ => {}
    }
    // A failed verify stops the call, unless `until` already took the stop
    // reason on this boundary (then the failure rides along in the result).
    if verify_failed.is_some() && stopped_by == "end" {
      stopped_by = "verify";
      break;
    }
  }
  let byte = until_memory.map(|m| engine.read(m.address));
  Ok(Run {
    frames,
    stopped_by,
    lcd_off_frames,
    byte,
    verify_failed,
  })
}

/// One running game: its engine, the ROM bytes (for `reset`), the path the
/// ROM was loaded from, the scope its save files are named with, and the
/// battery write count at the last battery flush.
struct Session {
  engine: Engine,
  rom: Vec<u8>,
  rom_path: PathBuf,
  scope: String,
  battery_flushed: u32,
}

impl Session {
  /// The save-state file for `slot`.
  fn slot_file(&self, slot: u8) -> PathBuf {
    save_file(&self.rom_path, &self.scope, &format!("ss{slot}"))
  }

  /// The battery file.
  fn battery_file(&self) -> PathBuf {
    save_file(&self.rom_path, &self.scope, "sav")
  }
}

/// Save-state slot the autosave writes after every `input` call and at exit.
const AUTOSAVE_SLOT: u8 = 0;

/// The file `<rom>-<scope>.<ext>` beside the ROM at `rom_path`. An empty scope
/// drops the `-<scope>` part, which is the desktop player's `<rom>.sav`.
fn save_file(rom_path: &Path, scope: &str, ext: &str) -> PathBuf {
  let mut name = rom_path.file_stem().unwrap_or_default().to_os_string();
  if !scope.is_empty() {
    name.push(format!("-{scope}"));
  }
  name.push(format!(".{ext}"));
  rom_path.with_file_name(name)
}

/// Reject a scope that is not a plain word, since it becomes part of a file
/// name: letters, digits, `-` and `_`, up to 32 characters. Empty is allowed.
fn check_scope(scope: &str) -> Result<(), rmcp::ErrorData> {
  let plain = scope.len() <= 32
    && scope
      .chars()
      .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
  if plain {
    Ok(())
  } else {
    Err(invalid(format!(
      "scope must be up to 32 letters, digits, '-' or '_', got {scope:?}"
    )))
  }
}

/// Encode the session's state into `slot` beside the ROM. Returns the file
/// written and its size.
fn write_slot(
  s: &Session,
  slot: u8,
) -> Result<(PathBuf, u64), rmcp::ErrorData> {
  let mut bytes = Vec::new();
  s.engine
    .save_state()
    .save_into(&mut bytes)
    .map_err(|e| err(format!("encode save state: {e}")))?;
  let path = s.slot_file(slot);
  write_atomic(&path, &bytes)
    .map_err(|e| err(format!("write {}: {e}", path.display())))?;
  Ok((path, bytes.len() as u64))
}

/// Write the battery file if cartridge RAM moved since the last write. The
/// write count is checked first, so an unchanged session copies no RAM.
fn write_battery_if_changed(s: &mut Session) -> Result<(), rmcp::ErrorData> {
  let writes = s.engine.battery_writes();
  if writes == s.battery_flushed {
    return Ok(());
  }
  let bytes = s.engine.save_battery_bytes();
  if !bytes.is_empty() {
    let path = s.battery_file();
    write_atomic(&path, &bytes)
      .map_err(|e| err(format!("write {}: {e}", path.display())))?;
  }
  s.battery_flushed = writes;
  Ok(())
}

/// Persist a session: its full state to the autosave slot, and the battery
/// file if cartridge RAM changed. The slot write is unconditional, because
/// in-game progress lives in work RAM, which leaves the battery file alone.
fn autosave(s: &mut Session) -> Result<(), rmcp::ErrorData> {
  write_slot(s, AUTOSAVE_SLOT)?;
  write_battery_if_changed(s)
}

/// Autosave every open session. Run when the MCP client disconnects, so a
/// clean exit keeps each session's last state. A failure is logged to stderr,
/// since the transport is already gone.
fn autosave_all(registry: &RefCell<Registry>) {
  let handles: Vec<Rc<RefCell<Session>>> =
    registry.borrow().sessions.values().cloned().collect();
  for handle in handles {
    if let Err(e) = autosave(&mut handle.borrow_mut()) {
      eprintln!("warning: autosave failed: {}", e.message);
    }
  }
}

/// Reject a slot outside `0..SLOTS`. The schema states the range too, but the
/// deserializer does not enforce it.
fn check_slot(slot: u8) -> Result<(), rmcp::ErrorData> {
  if slot < SLOTS {
    Ok(())
  } else {
    Err(invalid(format!("slot must be 0..{SLOTS}, got {slot}")))
  }
}

/// Write `bytes` to `path` through a temp file and a rename, so an interrupted
/// write leaves the slot's previous contents intact.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
  let mut tmp = path.as_os_str().to_owned();
  tmp.push(".tmp");
  std::fs::write(&tmp, bytes)?;
  std::fs::rename(&tmp, path)
}

/// Name -> session. Borrowed only to look up, insert or remove a handle; never
/// held while a session itself is borrowed. The server runs on a
/// single-threaded runtime (see `main`), so `Rc` and `RefCell` suffice: a
/// session holds a `Box<dyn RealTimeClock>`, which is neither `Send` nor `Sync`.
#[derive(Default)]
struct Registry {
  sessions: HashMap<String, Rc<RefCell<Session>>>,
}

/// The MCP server. Tool bodies are synchronous, so each runs without yielding
/// while it borrows a session; there is no await while any borrow is held.
struct GameBot {
  /// Shared with `main`, which autosaves every session when the client leaves.
  registry: Rc<RefCell<Registry>>,
}

// ---- Tool parameter / result types ------------------------------------------

/// Which session a call acts on. Flattened into every tool's params, so each
/// tool gains an optional `session` field without repeating its docs.
#[derive(Deserialize, JsonSchema)]
struct SessionRef {
  /// Session to act on. Sessions are created by `start_game` and removed by
  /// `close_session`.
  #[serde(default = "default_session")]
  session: String,
}

fn default_session() -> String {
  DEFAULT_SESSION.to_string()
}

impl SessionRef {
  fn name(&self) -> &str {
    &self.session
  }
}

#[derive(Deserialize, JsonSchema)]
struct StartGameParams {
  /// Absolute path to a `.gb` / `.gbc` ROM file.
  rom: String,
  /// Name for this session's save files, which sit beside the ROM as
  /// `<rom>-<scope>.sav` and `<rom>-<scope>.ss<N>`. Letters, digits, `-` and
  /// `_`, up to 32. Empty shares the desktop player's `<rom>.sav`.
  #[serde(default = "default_scope")]
  #[schemars(length(max = 32))]
  scope: String,
  #[serde(flatten)]
  sid: SessionRef,
}

fn default_scope() -> String {
  "agent".to_string()
}

#[derive(Serialize, JsonSchema)]
struct StartGameResult {
  /// Session the game was loaded into.
  session: String,
  /// Title from the ROM header.
  title: String,
  /// ROM size in bytes.
  size: u64,
  /// CGB flag from the header: `NotSupported` (DMG only), `Supported` (runs
  /// on DMG and CGB) or `Required` (CGB only).
  cgb: String,
  /// Cartridge mapper from the header, by its core name: `None`, `MBC1`,
  /// `MBC2`, `MBC3`, `MBC5`, `MBC6`, `MBC7`, `MMM01`, `HuC1`, `HuC3`,
  /// `PocketCamera` or `BandaiTama5`.
  mapper: String,
  /// ROM banks, from the header.
  rom_banks: usize,
  /// External RAM banks, from the header.
  ram_banks: usize,
  /// Hardware mode the engine runs in: `Dmg` or `Cgb`.
  mode: String,
}

#[derive(Deserialize, JsonSchema)]
struct ScreenshotParams {
  #[serde(flatten)]
  sid: SessionRef,
}

#[derive(Serialize, JsonSchema)]
struct ScreenshotResult {
  /// Absolute path of the PNG file.
  path: String,
  /// Completed frames when the capture was taken.
  frames_completed: u64,
}

#[derive(Deserialize, JsonSchema)]
struct ReadMemoryParams {
  /// Start address (0x0000..=0xFFFF).
  address: u16,
  /// Number of bytes to read (1..=0x400).
  length: u16,
  #[serde(flatten)]
  sid: SessionRef,
}

#[derive(Serialize, JsonSchema)]
struct ReadMemoryResult {
  address: u16,
  /// Space-separated lowercase hex, e.g. "00 ff 7b".
  hex: String,
}

#[derive(Deserialize, JsonSchema)]
struct WriteMemoryParams {
  /// Start address (0x0000..=0xFFFF).
  address: u16,
  /// Bytes to write, in order (1..=0x400).
  data: Vec<u8>,
  #[serde(flatten)]
  sid: SessionRef,
}

#[derive(Serialize, JsonSchema)]
struct WriteMemoryResult {
  /// Start address written.
  address: u16,
  /// Bytes written.
  written: usize,
}

#[derive(Serialize, JsonSchema)]
struct SerialResult {
  /// Serial bytes as UTF-8 (lossy).
  text: String,
  bytes: usize,
}

#[derive(Serialize, JsonSchema)]
struct InfoResult {
  /// Hardware mode: `Dmg` or `Cgb`.
  mode: String,
  /// Completed frames since power-on.
  frames_completed: u64,
  /// Count of magic breakpoints (`ld b,b`) executed.
  magic_breakpoints: u64,
  /// Whether the rumble motor is on.
  rumble: bool,
  /// Selected ROM bank.
  rom_bank: u32,
  /// Selected RAM bank, or null when none is selected.
  ram_bank: Option<u8>,
  /// Whether cartridge RAM is enabled.
  ram_enabled: bool,
}

#[derive(Deserialize, JsonSchema)]
struct SaveStateParams {
  /// Save-state slot, 0 to 9.
  #[schemars(range(min = 0, max = 9))]
  slot: u8,
  #[serde(flatten)]
  sid: SessionRef,
}

#[derive(Serialize, JsonSchema)]
struct SaveStateResult {
  /// Slot the state was written to or read from.
  slot: u8,
  /// Absolute path of the state file, beside the ROM.
  path: String,
  /// Size of the state file in bytes.
  bytes: u64,
}

#[derive(Serialize, JsonSchema)]
struct ListStatesResult {
  /// Slots that hold a state file, ascending.
  slots: Vec<u8>,
}

#[derive(Serialize, JsonSchema)]
struct DumpResult {
  /// Program counter.
  pc: u16,
  /// Stack pointer.
  sp: u16,
  /// Accumulator.
  a: u8,
  /// Flags register.
  f: u8,
  /// Register B.
  b: u8,
  /// Register C.
  c: u8,
  /// Register D.
  d: u8,
  /// Register E.
  e: u8,
  /// Register H.
  h: u8,
  /// Register L.
  l: u8,
  /// Interrupt master enable.
  ime: bool,
  /// Whether the CPU is halted.
  halt: bool,
  /// Completed frames since power-on.
  frames_completed: u64,
}

#[derive(Serialize, JsonSchema)]
struct SessionInfo {
  /// Session name.
  session: String,
  /// ROM file the session runs. Its save-state slots sit beside it.
  rom: String,
  /// Completed frames in this session.
  frames_completed: u64,
}

#[derive(Serialize, JsonSchema)]
struct ListSessionsResult {
  /// Open sessions.
  sessions: Vec<SessionInfo>,
}

#[derive(Serialize, JsonSchema)]
struct CloseSessionResult {
  /// Session that was closed.
  session: String,
}

/// A button, spelled as the core names it. The schema lists only these
/// spellings; lowercase also decodes, through the aliases.
#[derive(Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
enum ButtonName {
  #[serde(alias = "right")]
  Right,
  #[serde(alias = "left")]
  Left,
  #[serde(alias = "up")]
  Up,
  #[serde(alias = "down")]
  Down,
  #[serde(alias = "a")]
  A,
  #[serde(alias = "b")]
  B,
  #[serde(alias = "select")]
  Select,
  #[serde(alias = "start")]
  Start,
}

impl ButtonName {
  fn button(self) -> Button {
    match self {
      Self::Right => Button::Right,
      Self::Left => Button::Left,
      Self::Up => Button::Up,
      Self::Down => Button::Down,
      Self::A => Button::A,
      Self::B => Button::B,
      Self::Select => Button::Select,
      Self::Start => Button::Start,
    }
  }
}

/// How a memory condition compares the byte at its address against the
/// baseline captured before the scope ran.
#[derive(Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum MemoryOp {
  /// Byte equals `value`.
  Eq,
  /// Byte differs from `value`.
  Ne,
  /// Byte differs from the baseline captured before the scope ran.
  Changed,
  /// Byte stays equal for `frames` consecutive evaluated boundaries.
  Stable,
}

/// A condition on one byte of the address space. Checked at frame boundaries;
/// game-agnostic: the server never interprets the address.
#[derive(Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Memory {
  /// Byte to watch. Any u16 the bus routes; ROM, WRAMX and VRAM reads reflect
  /// the bank the game has selected.
  address: u16,
  /// How the watched byte decides the condition.
  op: MemoryOp,
  /// Required by `eq`/`ne`, refused by the other ops.
  #[serde(default)]
  value: Option<u8>,
  /// Required by `stable` (at least 1), refused by the other ops.
  #[serde(default)]
  frames: Option<u8>,
}

impl Memory {
  /// The semantic checks the type system cannot carry: which companions each
  /// op needs and refuses. Mirrors the `Until::Magic { magic: false }`
  /// pattern of refusing nonsense up front.
  fn check(self) -> Result<(), String> {
    match self.op {
      MemoryOp::Eq | MemoryOp::Ne => {
        if self.value.is_none() {
          return Err(format!("op {:?} requires value", self.op));
        }
        if self.frames.is_some() {
          return Err(format!("op {:?} takes no frames", self.op));
        }
      }
      MemoryOp::Changed => {
        if self.value.is_some() || self.frames.is_some() {
          return Err("op changed takes no value or frames".to_string());
        }
      }
      MemoryOp::Stable => {
        if self.value.is_some() {
          return Err("op stable takes no value".to_string());
        }
        match self.frames {
          None => return Err("op stable requires frames".to_string()),
          Some(0) => {
            return Err("op stable: frames must be at least 1".to_string());
          }
          Some(_) => {}
        }
      }
    }
    Ok(())
  }
}

// The wire shape of `until`: one flat record of optional fields, converted
// with explicit errors. A serde untagged enum would collapse every shape
// mistake into "data did not match any variant" before validation could name
// it.
/// A stop condition: exactly one of `pc`, `magic`, or a memory condition
/// (`address` with `op`, plus `value` for eq/ne or `frames` for stable).
#[derive(Deserialize, JsonSchema, Clone, Copy, Debug)]
#[serde(deny_unknown_fields)]
#[schemars(deny_unknown_fields)]
struct UntilWire {
  /// Stop when PC equals this address.
  pc: Option<u16>,
  /// Stop when a magic breakpoint (`ld b,b`) runs; must be true.
  magic: Option<bool>,
  /// Memory form: the byte to watch.
  address: Option<u16>,
  /// Memory form: how the watched byte decides.
  op: Option<MemoryOp>,
  /// Memory form: companion of eq/ne.
  value: Option<u8>,
  /// Memory form: companion of stable.
  frames: Option<u8>,
}

/// Convert the wire record into the runtime condition, naming every mistake.
fn resolve_until(w: UntilWire) -> Result<Option<Until>, ScheduleError> {
  let bad = |problem: String| ScheduleError::BadUntil { problem };
  let memory_fields = [
    w.address.is_some(),
    w.op.is_some(),
    w.value.is_some(),
    w.frames.is_some(),
  ];
  let forms = usize::from(w.pc.is_some())
    + usize::from(w.magic.is_some())
    + usize::from(memory_fields.iter().any(|x| *x));
  if forms > 1 {
    return Err(bad(
      "exactly one form: pc, magic, or a memory condition".into(),
    ));
  }
  if forms == 0 {
    return Err(bad(
      "until needs a form: pc, magic, or a memory condition".into(),
    ));
  }
  if let Some(pc) = w.pc {
    return Ok(Some(Until::Pc { pc }));
  }
  if let Some(magic) = w.magic {
    if !magic {
      return Err(ScheduleError::MagicFalse);
    }
    return Ok(Some(Until::Magic));
  }
  let (Some(address), Some(op)) = (w.address, w.op) else {
    return Err(bad("memory form needs address and op".into()));
  };
  let memory = Memory {
    address,
    op,
    value: w.value,
    frames: w.frames,
  };
  memory.check().map_err(bad)?;
  Ok(Some(Until::Memory(memory)))
}

fn default_frames() -> u32 {
  6
}

/// One action in a lane: hold `button` for `frames` frames, or wait when
/// `button` is omitted.
#[derive(Deserialize, JsonSchema, Clone, Copy, Debug)]
#[serde(deny_unknown_fields)]
struct Action {
  /// Button to hold down. Omit for a wait.
  button: Option<ButtonName>,
  /// Frames to run, at least 1. The default is 6 frames (about 100 ms).
  #[serde(default = "default_frames")]
  #[schemars(range(min = 1), example = &6)]
  frames: u32,
  /// Optional condition on one byte of the address space. It is sampled at
  /// every frame boundary of the action's span and decided at the span's last
  /// frame — or at the next frame that completes if that frame has the LCD
  /// off, whose read can include effects of later actions. A failure stops
  /// the call with `stopped_by: "verify"`. The server never interprets the
  /// address, so a game-agnostic caller picks it.
  #[serde(default)]
  verify: Option<Memory>,
}

/// A stop condition, checked at each frame boundary. Exactly one form.
///
/// Decoded from [`UntilWire`], a flat record of optional fields: a serde
/// untagged enum would collapse every shape mistake into "data did not match
/// any variant" before validation could name it.
#[derive(Clone, Copy, Debug)]
enum Until {
  /// Stop when PC equals this address.
  Pc { pc: u16 },
  /// Stop when a magic breakpoint (`ld b,b`) runs.
  Magic,
  /// Stop when the watched byte satisfies the condition.
  Memory(Memory),
}

#[derive(Deserialize, JsonSchema)]
struct InputParams {
  /// The schedule: a list of lanes, each a list of actions. Lanes run at the
  /// same time from frame 0, and the actions in a lane run in order. The
  /// schedule's length is its longest lane.
  #[schemars(length(min = 1))]
  actions: Vec<Vec<Action>>,
  /// Stop early when this condition is first met: a PC, a magic breakpoint,
  /// or a memory condition on one byte. Exactly one form: `pc`, `magic`, or
  /// `address` with `op` (`value` for eq/ne, `frames` for stable).
  until: Option<UntilWire>,
  /// Directory to write one PNG per frame run, as `frame-0000.png`, and so on.
  capture: Option<String>,
  #[serde(flatten)]
  sid: SessionRef,
}

#[derive(Serialize, JsonSchema)]
struct InputResult {
  /// Frames run by this call: the schedule's length, or fewer if `until` or a
  /// failed `verify` stopped it.
  frames: u32,
  /// Why the call ended: `end` (the schedule finished), `pc`, `magic`,
  /// `memory` (a memory `until` fired), or `verify` (an action's verified
  /// condition failed).
  stopped_by: String,
  /// The engine's completed-frame counter after the call. It moves only for
  /// frames run with the LCD on, so it advances by `frames - lcd_off_frames`.
  frames_completed: u64,
  /// Frames in which the LCD was off, so that no picture was completed. They
  /// run the game, but do not advance `frames_completed`.
  lcd_off_frames: u32,
  /// The watched byte read after the last frame run. Omitted unless `until`
  /// was a memory condition: at the stop frame, or at the end when the
  /// schedule ran out.
  #[serde(skip_serializing_if = "Option::is_none")]
  byte: Option<u8>,
  /// The first verified action whose condition failed: where it sits, the
  /// byte observed at its last evaluated boundary, and its baseline. Omitted
  /// when every verified action's condition held. An action whose span never
  /// reaches a completed frame (the LCD stays off to the end) is not decided
  /// and reports no failure.
  #[serde(skip_serializing_if = "Option::is_none")]
  verify_failed: Option<VerifyFail>,
}

/// Where a failed `verify` sits and what it saw.
#[derive(Serialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
struct VerifyFail {
  /// Lane the action sits in.
  lane: usize,
  /// Action index within that lane.
  action: usize,
  /// Byte observed at the action's last evaluated boundary.
  observed: u8,
  /// Byte read before the action's first frame.
  baseline: u8,
}

// ---- Session plumbing -------------------------------------------------------

impl GameBot {
  /// Insert a new session, or replace the game of an existing one. The
  /// registry borrow is released before the old session is borrowed.
  fn install(
    &self,
    name: &str,
    session: Session,
  ) -> Result<(), rmcp::ErrorData> {
    let existing = {
      let mut registry = self.registry.borrow_mut();
      if let Some(handle) = registry.sessions.get(name) {
        handle.clone()
      } else {
        if registry.sessions.len() >= MAX_SESSIONS {
          return Err(invalid(format!(
            "session limit reached ({MAX_SESSIONS}); close_session one first"
          )));
        }
        registry
          .sessions
          .insert(name.to_string(), Rc::new(RefCell::new(session)));
        return Ok(());
      }
    };
    *existing.borrow_mut() = session;
    Ok(())
  }

  /// Clone out the handle for a session. Borrows the registry only for the
  /// map lookup.
  fn handle(
    &self,
    name: &str,
  ) -> Result<Rc<RefCell<Session>>, rmcp::ErrorData> {
    let registry = self.registry.borrow();
    let found = registry.sessions.get(name).cloned();
    found.ok_or_else(|| {
      invalid(format!(
        "no game in session '{name}'; call start_game first"
      ))
    })
  }

  /// Run `f` against one session, borrowing only that session.
  fn with_session<R>(
    &self,
    sid: &SessionRef,
    f: impl FnOnce(&mut Session) -> Result<R, rmcp::ErrorData>,
  ) -> Result<R, rmcp::ErrorData> {
    let handle = self.handle(sid.name())?;
    let mut guard = handle.borrow_mut();
    f(&mut guard)
  }
}

// ---- Tool implementations ---------------------------------------------------

#[tool_router]
impl GameBot {
  /// Load a ROM into a fresh engine in a named session, replacing that
  /// session's previous game.
  #[tool(
    name = "start_game",
    description = "Load a ROM file into a fresh emulator engine in a named session (default: \"default\"), replacing that session's game. Resumes the battery file `<rom>-<scope>.sav` if it exists (scope defaults to \"agent\"; empty shares the desktop player's `<rom>.sav`). Reports the header."
  )]
  async fn start_game(
    &self,
    params: Parameters<StartGameParams>,
  ) -> Result<Json<StartGameResult>, rmcp::ErrorData> {
    let p = params.0;
    let name = p.sid.name().to_string();
    check_scope(&p.scope)?;
    // Check the size before reading, so an oversized file is refused rather
    // than loaded whole.
    let on_disk = std::fs::metadata(&p.rom)
      .map_err(|e| err(format!("read {}: {e}", p.rom)))?
      .len();
    if on_disk > MAX_ROM_BYTES {
      return Err(invalid(format!(
        "{} is {on_disk} bytes, over the {MAX_ROM_BYTES}-byte cap; no Game Boy cartridge is larger",
        p.rom
      )));
    }
    let bytes =
      std::fs::read(&p.rom).map_err(|e| err(format!("read {}: {e}", p.rom)))?;
    let size = bytes.len() as u64;
    let mut engine = Engine::new(bytes.clone())
      .map_err(|e| invalid(format!("invalid ROM: {e}")))?;

    // Resume the scope's battery file if it exists, as the desktop player
    // resumes its save. Save states are not loaded here: they are explicit.
    let rom_path = PathBuf::from(&p.rom);
    let battery = save_file(&rom_path, &p.scope, "sav");
    match std::fs::read(&battery) {
      Ok(data) => engine.load_battery_bytes(&data),
      Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
      Err(e) => return Err(err(format!("read {}: {e}", battery.display()))),
    }

    // Read the header before moving the engine in, so the title/CGB flags
    // are reported from this ROM even after reset.
    let header = engine.header().map_err(err)?;
    let title = header.title().map(ToString::to_string).unwrap_or_default();
    let cgb = format!("{:?}", header.cgb());
    let mapper = format!("{:?}", header.mapper_type().map_err(err)?);
    let rom_banks = header.rom_banks().map_err(err)?;
    let ram_banks = header.ram_banks().map_err(err)?;
    let mode = format!("{:?}", engine.mode());

    let battery_flushed = engine.battery_writes();
    self.install(
      &name,
      Session {
        engine,
        rom: bytes,
        rom_path,
        scope: p.scope,
        battery_flushed,
      },
    )?;

    Ok(Json(StartGameResult {
      session: name,
      title,
      size,
      cgb,
      mapper,
      rom_banks,
      ram_banks,
      mode,
    }))
  }

  /// Cold-boot the session's ROM: fresh engine, zeroed RAM, PC at $0100.
  /// Battery RAM and save-state slots are kept.
  #[tool(
    name = "reset",
    description = "Cold-boot the session's ROM (fresh engine, PC at $0100). Battery RAM and save-state slots are kept."
  )]
  async fn reset(
    &self,
    params: Parameters<SessionRef>,
  ) -> Result<Json<InfoResult>, rmcp::ErrorData> {
    self.with_session(&params.0, |s| {
      // Persist the run being replaced first, so a reset cannot lose its
      // last state.
      autosave(s)?;
      // Battery RAM outlives a power cycle. Without it, the next save in the
      // game would overwrite the battery file with blank RAM.
      let battery = s.engine.save_battery_bytes();
      s.engine = Engine::new(s.rom.clone())
        .map_err(|e| err(format!("invalid ROM on reset: {e}")))?;
      if !battery.is_empty() {
        s.engine.load_battery_bytes(&battery);
      }
      s.battery_flushed = s.engine.battery_writes();
      Ok(Json(engine_info(s)))
    })
  }

  /// Report system mode, frame counter, mapper bank state, and magic
  /// breakpoint count.
  #[tool(
    name = "info",
    description = "Report system mode (DMG/CGB), completed frames, mapper bank state, rumble, and magic breakpoint count."
  )]
  async fn info(
    &self,
    params: Parameters<SessionRef>,
  ) -> Result<Json<InfoResult>, rmcp::ErrorData> {
    self.with_session(&params.0, |s| Ok(Json(engine_info(s))))
  }

  /// Capture the last completed frame as a PNG under the system temp dir and
  /// return its path. Uses the completed frame, never the mid-frame
  /// framebuffer, so captures never tear.
  #[tool(
    name = "screenshot",
    description = "Capture the last completed frame as a PNG. Returns the absolute path of the file, written under the system temp dir."
  )]
  fn screenshot(
    &self,
    params: Parameters<ScreenshotParams>,
  ) -> Result<Json<ScreenshotResult>, rmcp::ErrorData> {
    let p = params.0;
    // Copy the 46 KB frame out, then release the session lock before PNG
    // encoding and file I/O.
    let (pixels, frames_completed) = self.with_session(&p.sid, |s| {
      Ok((
        s.engine.completed_frame().to_vec(),
        s.engine.frames_completed(),
      ))
    })?;
    let png = framebuffer_to_png(&pixels).map_err(err)?;
    // One directory per server process, so concurrent servers never collide.
    let dir =
      std::env::temp_dir().join(format!("spelpojk-mcp-{}", std::process::id()));
    std::fs::create_dir_all(&dir)
      .map_err(|e| err(format!("create {}: {e}", dir.display())))?;
    // Session names are caller-chosen, so keep only path-safe characters.
    let session: String = p
      .sid
      .name()
      .chars()
      .map(|c| {
        if c.is_ascii_alphanumeric() || c == '-' {
          c
        } else {
          '_'
        }
      })
      .collect();
    let file = dir.join(format!("{session}-{frames_completed}.png"));
    std::fs::write(&file, &png)
      .map_err(|e| err(format!("write {}: {e}", file.display())))?;
    Ok(Json(ScreenshotResult {
      path: file.to_string_lossy().into_owned(),
      frames_completed,
    }))
  }

  /// Play a schedule of button presses. The only tool that advances the
  /// emulator: every frame runs here.
  #[tool(
    name = "input",
    description = "Play a schedule of button presses; the only tool that advances the emulator. `actions` is a list of lanes, each a list of actions run in order; lanes run at the same time from frame 0, so a sequence of presses belongs in one lane, and lanes are for things that happen together. An action holds `button` for `frames` (default 6, about 100 ms), or waits when `button` is omitted. The schedule's length is its longest lane, at most 10,000 frames. Two adjacent presses of the same button in one lane are an error: put a wait between them. `until` stops early at a PC, a magic breakpoint, or when a memory condition fires: `{\"address\": N, \"op\": \"eq|ne|changed|stable\", \"value\": N?, \"frames\": N?}` — `eq`/`ne` need `value`, `stable` needs `frames` (at least 1), `changed` takes neither; the server never interprets the address, so for bank-switched ROM/WRAM/VRAM it reflects the bank the game has selected at that moment. An action's `verify` takes the same memory shape: the byte is sampled at every frame boundary of the action and decided at its last frame — or at the next frame that completes if that frame has the LCD off, whose read can include effects of later actions — and a failure stops the call with `stopped_by: \"verify\"`, naming lane and action in `verify_failed` with the observed and baseline bytes; the baseline is read before the action's first frame, and once an action is decided it is never checked again. An action whose last frame never completes (the LCD stays off to the end of the schedule) is not decided and reports no failure. A memory `until` reports the watched byte after the last frame in `byte`. `capture` writes a PNG per frame. Returns `frames` run, why the call stopped, and the frame counters. `frames_completed` moves only for frames with the LCD on; `lcd_off_frames` counts the rest. Every call then autosaves: the state goes to save-state slot 0, and the battery file (`<rom>-<scope>.sav`) is written if cartridge RAM changed."
  )]
  fn input(
    &self,
    params: Parameters<InputParams>,
  ) -> Result<Json<InputResult>, rmcp::ErrorData> {
    let p = params.0;
    let schedule = plan(&p.actions).map_err(invalid)?;
    let until = match p.until {
      Some(w) => resolve_until(w).map_err(invalid)?,
      None => None,
    };
    let capture = p.capture.as_deref().map(Path::new);
    if let Some(dir) = capture {
      std::fs::create_dir_all(dir)
        .map_err(|e| err(format!("mkdir {}: {e}", dir.display())))?;
    }
    self.with_session(&p.sid, |s| {
      let run = run_plan(&mut s.engine, &schedule, until, capture)?;
      autosave(s)?;
      Ok(Json(InputResult {
        frames: run.frames,
        stopped_by: run.stopped_by.to_string(),
        frames_completed: s.engine.frames_completed(),
        lcd_off_frames: run.lcd_off_frames,
        byte: run.byte,
        verify_failed: run.verify_failed,
      }))
    })
  }

  /// Peek a range of the address space through the bus: WRAM, VRAM, OAM,
  /// palettes, cartridge RAM and ROM are all readable here. Reads are pure
  /// bus dispatch: the byte is whatever the bus returns at that address with
  /// the banks the game has currently selected (ROM/WRAMX/VRAM reads reflect
  /// the selected bank).
  #[tool(
    name = "read_memory",
    description = "Read up to 0x400 bytes from the address space (bus-routed: WRAM/VRAM/OAM/palette/cart RAM). Returns hex. ROM/WRAMX/VRAM reads reflect the bank the game has selected."
  )]
  fn read_memory(
    &self,
    params: Parameters<ReadMemoryParams>,
  ) -> Result<Json<ReadMemoryResult>, rmcp::ErrorData> {
    let p = params.0;
    if p.length == 0 || usize::from(p.length) > MAX_MEMORY_OPS {
      return Err(invalid(format!("length must be 1..={MAX_MEMORY_OPS:#X}")));
    }
    self.with_session(&p.sid, |s| {
      let hex = (0..p.length)
        .map(|offset| {
          format!("{:02x}", s.engine.read(p.address.wrapping_add(offset)))
        })
        .collect::<Vec<_>>()
        .join(" ");
      Ok(Json(ReadMemoryResult {
        address: p.address,
        hex,
      }))
    })
  }

  /// Poke bytes into the address space through the bus.
  #[tool(
    name = "write_memory",
    description = "Write up to 0x400 bytes into the address space through the bus (ROM writes go to the mapper)."
  )]
  fn write_memory(
    &self,
    params: Parameters<WriteMemoryParams>,
  ) -> Result<Json<WriteMemoryResult>, rmcp::ErrorData> {
    let p = params.0;
    if p.data.is_empty() || p.data.len() > MAX_MEMORY_OPS {
      return Err(invalid(format!(
        "data must be 1..={MAX_MEMORY_OPS:#X} bytes"
      )));
    }
    self.with_session(&p.sid, |s| {
      for (offset, &byte) in (0u16..).zip(p.data.iter()) {
        s.engine.write(p.address.wrapping_add(offset), byte);
      }
      Ok(Json(WriteMemoryResult {
        address: p.address,
        written: p.data.len(),
      }))
    })
  }

  /// Drain the serial output queue. Blargg-style test ROMs report PASS/FAIL
  /// and diagnostics here; returns the bytes as UTF-8 (lossy).
  #[tool(
    name = "serial",
    description = "Drain the serial output queue (test ROMs report PASS/FAIL here). Returns text and byte count."
  )]
  async fn serial(
    &self,
    params: Parameters<SessionRef>,
  ) -> Result<Json<SerialResult>, rmcp::ErrorData> {
    self.with_session(&params.0, |s| {
      let bytes = s.engine.take_serial();
      Ok(Json(SerialResult {
        text: String::from_utf8_lossy(&bytes).into_owned(),
        bytes: bytes.len(),
      }))
    })
  }

  /// Snapshot the engine's internal state (RAM + registers + mapper) into a
  /// numbered slot beside the ROM.
  #[tool(
    name = "save_state",
    description = "Snapshot the engine's internal state into a numbered slot (0-9), written as a file beside the ROM. Overwrites the slot. The file survives the server exiting."
  )]
  fn save_state(
    &self,
    params: Parameters<SaveStateParams>,
  ) -> Result<Json<SaveStateResult>, rmcp::ErrorData> {
    let p = params.0;
    check_slot(p.slot)?;
    self.with_session(&p.sid, |s| {
      let (path, bytes) = write_slot(s, p.slot)?;
      Ok(Json(SaveStateResult {
        slot: p.slot,
        path: path.to_string_lossy().into_owned(),
        bytes,
      }))
    })
  }

  /// Restore the engine from a numbered slot.
  #[tool(
    name = "load_state",
    description = "Restore the engine from a numbered save-state slot (0-9). Errors if the slot is empty. Use list_states to see filled slots."
  )]
  fn load_state(
    &self,
    params: Parameters<SaveStateParams>,
  ) -> Result<Json<SaveStateResult>, rmcp::ErrorData> {
    let p = params.0;
    check_slot(p.slot)?;
    self.with_session(&p.sid, |s| {
      let path = s.slot_file(p.slot);
      let bytes = std::fs::read(&path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => {
          invalid(format!("slot {} is empty; call save_state first", p.slot))
        }
        _ => err(format!("read {}: {e}", path.display())),
      })?;
      let save = SaveState::load_from_bytes(&bytes)
        .map_err(|e| err(format!("decode save state: {e}")))?;
      s.engine
        .load_state(save)
        .map_err(|e| err(format!("restore save state: {e}")))?;
      Ok(Json(SaveStateResult {
        slot: p.slot,
        path: path.to_string_lossy().into_owned(),
        bytes: bytes.len() as u64,
      }))
    })
  }

  /// List the filled save-state slots.
  #[tool(
    name = "list_states",
    description = "List the numbered save-state slots (0-9) that hold a state file beside the ROM."
  )]
  async fn list_states(
    &self,
    params: Parameters<SessionRef>,
  ) -> Result<Json<ListStatesResult>, rmcp::ErrorData> {
    self.with_session(&params.0, |s| {
      let slots = (0..SLOTS)
        .filter(|&slot| s.slot_file(slot).is_file())
        .collect();
      Ok(Json(ListStatesResult { slots }))
    })
  }

  /// Dump the CPU registers for debugging.
  #[tool(
    name = "dump",
    description = "Dump the current CPU registers (PC, SP, AF, BC, DE, HL, IME, HALT) and frame counter for debugging."
  )]
  async fn dump(
    &self,
    params: Parameters<SessionRef>,
  ) -> Result<Json<DumpResult>, rmcp::ErrorData> {
    self.with_session(&params.0, |s| {
      let r = s.engine.cpu_regs();
      Ok(Json(DumpResult {
        pc: r.pc(),
        sp: r.sp(),
        a: r.a(),
        f: r.f(),
        b: r.b(),
        c: r.c(),
        d: r.d(),
        e: r.e(),
        h: r.h(),
        l: r.l(),
        ime: r.ime(),
        halt: r.halt(),
        frames_completed: s.engine.frames_completed(),
      }))
    })
  }

  /// List open sessions and their frame counters.
  #[tool(
    name = "list_sessions",
    description = "List open sessions with their ROM path and completed frame count."
  )]
  async fn list_sessions(
    &self,
  ) -> Result<Json<ListSessionsResult>, rmcp::ErrorData> {
    // Clone the handles under the registry borrow, then borrow each session in
    // turn with the registry released.
    let handles: Vec<(String, Rc<RefCell<Session>>)> = {
      let registry = self.registry.borrow();
      registry
        .sessions
        .iter()
        .map(|(name, h)| (name.clone(), h.clone()))
        .collect()
    };
    let mut sessions: Vec<SessionInfo> = handles
      .into_iter()
      .map(|(name, h)| {
        let s = h.borrow();
        SessionInfo {
          session: name,
          rom: s.rom_path.to_string_lossy().into_owned(),
          frames_completed: s.engine.frames_completed(),
        }
      })
      .collect();
    sessions.sort_by(|a, b| a.session.cmp(&b.session));
    Ok(Json(ListSessionsResult { sessions }))
  }

  /// Drop a session and everything it holds.
  #[tool(
    name = "close_session",
    description = "Close a session, dropping its engine and ROM. Save-state files stay beside the ROM. Frees capacity for start_game."
  )]
  async fn close_session(
    &self,
    params: Parameters<SessionRef>,
  ) -> Result<Json<CloseSessionResult>, rmcp::ErrorData> {
    let name = params.0.name().to_string();
    let handle = self
      .registry
      .borrow()
      .sessions
      .get(&name)
      .cloned()
      .ok_or_else(|| invalid(format!("no session '{name}'")))?;
    // Persist before dropping, so closing a session keeps its last state.
    autosave(&mut handle.borrow_mut())?;
    self.registry.borrow_mut().sessions.remove(&name);
    Ok(Json(CloseSessionResult { session: name }))
  }
}

#[allow(
  clippy::unused_async_trait_impl,
  reason = "rmcp's tool_handler emits list_tools as an async fn with no await"
)]
#[tool_handler]
impl ServerHandler for GameBot {
  /// Advertise our identity (not rmcp's default) and the tool capability.
  fn get_info(&self) -> rmcp::model::ServerConfig {
    rmcp::model::ServerConfig::new(
      rmcp::model::ServerCapabilities::builder()
        .enable_tools()
        .build(),
    )
    .with_server_info(rmcp::model::Implementation::new(
      "spelpojk",
      env!("CARGO_PKG_VERSION"),
    ))
  }
}

/// Shared `info`/`reset` projection of a live session's engine.
fn engine_info(s: &Session) -> InfoResult {
  let mapper = s.engine.debug_mapper();
  InfoResult {
    mode: format!("{:?}", s.engine.mode()),
    frames_completed: s.engine.frames_completed(),
    magic_breakpoints: s.engine.debug_magic_breakpoints(),
    rumble: s.engine.rumble(),
    rom_bank: mapper.rom_bank(),
    ram_bank: mapper.ram_bank(),
    ram_enabled: mapper.ram_enabled(),
  }
}

/// Why the server stopped with an error rather than a clean transport close.
#[derive(Debug, thiserror::Error)]
enum ServerError {
  #[error("MCP handshake failed: {0}")]
  Handshake(Box<rmcp::service::ServerInitializeError>),
  #[error("MCP service loop failed: {0}")]
  Service(#[from] tokio::task::JoinError),
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), ServerError> {
  // The `local` feature makes `serve_server` use `spawn_local`, which is only
  // valid while a `LocalSet` is active. `run_until` enters that context for the
  // whole duration of the serve loop, so spawned tasks land on it.
  tokio::task::LocalSet::new()
    .run_until(async {
      let registry = Rc::new(RefCell::new(Registry::default()));
      let server = GameBot {
        registry: Rc::clone(&registry),
      };
      // Stdio transport: the MCP client reads/writes JSON-RPC over our stdin/stdout.
      // `serve_server` completes the handshake and spawns the service loop;
      // `waiting` keeps this task alive until the transport closes.
      let service = serve_server(server, rmcp::transport::stdio())
        .await
        .map_err(|e| ServerError::Handshake(Box::new(e)))?;
      let waited = service.waiting().await;
      // The client is gone: keep each open session's last state before exit.
      autosave_all(&registry);
      waited?;
      Ok::<(), ServerError>(())
    })
    .await
}

#[cfg(test)]
mod tests {
  use super::*;

  /// A 32 KiB ROM the header validator accepts: mapper None, no RAM, valid
  /// header checksum.
  fn test_rom() -> Vec<u8> {
    rom_with_header(0x00, 0x00)
  }

  /// A 32 KiB ROM with the given mapper (`0x47`) and RAM (`0x49`) header
  /// bytes and a valid header checksum.
  fn rom_with_header(mapper: u8, ram: u8) -> Vec<u8> {
    let mut rom = vec![0u8; 32 * 1024];
    rom[0x0143] = 0xC0; // CGB required
    rom[0x0147] = mapper;
    rom[0x0148] = 0x00; // 32 KiB
    rom[0x0149] = ram;
    let mut checksum: u8 = 0;
    for &b in &rom[0x0134..=0x014C] {
      checksum = checksum.wrapping_sub(b).wrapping_sub(1);
    }
    rom[0x014D] = checksum;
    rom
  }

  /// The test ROM with a small program at 0x0100 that turns the LCD off for
  /// ~15 frames, back on, then spins: `di`-free, no writes except LCDC, so
  /// WRAM keeps whatever a test poked before the run.
  ///
  /// ```text
  /// 0100: 3E 00  ld a,$00        0104: 06 FF  ld b,$FF
  /// 0102: E0 40  ldh [$40],a     0106: 0E FF  ld c,$FF   (outer x255)
  ///       (LCD off)             0108: 0D 20 FD  dec c; jr nz (inner x255)
  ///                             010B: 05 20 F8  dec b; jr nz (outer)
  ///       010E: 3E 91  ld a,$91  0112: 18 FE  jr $-2  (spin, LCD on)
  ///       0110: E0 40  ldh [$40],a
  /// ```
  fn lcd_toggle_rom() -> Vec<u8> {
    let mut rom = test_rom();
    rom[0x0100..=0x0113].copy_from_slice(&[
      0x3E, 0x00, 0xE0, 0x40, // LCD off
      0x06, 0xFF, 0x0E, 0xFF, // b, c = 255
      0x0D, 0x20, 0xFD, // inner: dec c; jr nz
      0x05, 0x20, 0xF8, // outer: dec b; jr nz
      0x3E, 0x91, 0xE0, 0x40, // LCD on
      0x18, 0xFE, // spin
    ]);
    rom
  }

  #[test]
  fn autosave_writes_the_battery_file_only_once_ram_moves() {
    let dir = std::env::temp_dir()
      .join(format!("spelpojk-autosave-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let rom_path = dir.join("bat.gb");
    // MBC1 + RAM + battery, 8 KiB of RAM.
    let rom = rom_with_header(0x03, 0x02);
    std::fs::write(&rom_path, &rom).expect("write ROM");
    let mut s = Session {
      engine: Engine::new(rom.clone()).expect("valid test ROM"),
      rom,
      rom_path: rom_path.clone(),
      scope: "agent".to_string(),
      battery_flushed: 0,
    };

    // Slot 0 is written even with no RAM change; the battery file is not.
    autosave(&mut s).expect("autosave");
    assert!(s.slot_file(AUTOSAVE_SLOT).is_file());
    assert!(!s.battery_file().exists(), "no RAM change yet");

    // Enable RAM through the ROM window, then write into it.
    s.engine.write(0x0000, 0x0A);
    s.engine.write(0xA000, 0x5A);
    autosave(&mut s).expect("autosave");
    let battery = std::fs::read(s.battery_file()).expect("battery file");
    assert_eq!(battery[0], 0x5A);

    std::fs::remove_dir_all(&dir).expect("clean up");
  }

  fn session() -> Session {
    let rom = test_rom();
    Session {
      engine: Engine::new(rom.clone()).expect("valid test ROM"),
      rom,
      rom_path: PathBuf::new(),
      scope: "agent".to_string(),
      battery_flushed: 0,
    }
  }

  #[test]
  fn session_limit_refuses_the_ninth() {
    let bot = GameBot {
      registry: Rc::new(RefCell::new(Registry::default())),
    };
    for i in 0..MAX_SESSIONS {
      bot
        .install(&format!("s{i}"), session())
        .expect("within the limit");
    }
    assert!(bot.install("one-too-many", session()).is_err());
    // Replacing an existing session is not a new session, so it still works.
    bot
      .install("s0", session())
      .expect("replace is allowed at the limit");
  }

  #[test]
  fn save_files_are_named_beside_the_rom_by_scope() {
    assert_eq!(
      save_file(Path::new("/roms/PokemonRed.gb"), "agent", "ss0"),
      Path::new("/roms/PokemonRed-agent.ss0")
    );
    // A dot in the ROM's name is not taken for its extension.
    assert_eq!(
      save_file(Path::new("/roms/foo.v1.gb"), "agent", "sav"),
      Path::new("/roms/foo.v1-agent.sav")
    );
    // An empty scope is the desktop player's file.
    assert_eq!(
      save_file(Path::new("/roms/Tetris DX.gbc"), "", "sav"),
      Path::new("/roms/Tetris DX.sav")
    );
    assert!(check_slot(9).is_ok());
    assert!(check_slot(SLOTS).is_err());
    assert!(check_scope("agent_2-b").is_ok());
    assert!(check_scope("").is_ok());
    assert!(check_scope("../etc").is_err());
    assert!(check_scope(&"x".repeat(33)).is_err());
  }

  #[test]
  fn a_saved_slot_restores_into_the_engine_and_is_listed() {
    let dir = std::env::temp_dir()
      .join(format!("spelpojk-slot-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let rom_path = dir.join("slot.gb");
    let rom = test_rom();
    std::fs::write(&rom_path, &rom).expect("write ROM");

    let bot = GameBot {
      registry: Rc::new(RefCell::new(Registry::default())),
    };
    bot
      .install(
        "t",
        Session {
          engine: Engine::new(rom.clone()).expect("valid test ROM"),
          rom,
          rom_path: rom_path.clone(),
          scope: "agent".to_string(),
          battery_flushed: 0,
        },
      )
      .expect("install");
    let sid = SessionRef {
      session: "t".to_string(),
    };
    let slot = |slot| SaveStateParams {
      slot,
      sid: SessionRef {
        session: "t".to_string(),
      },
    };

    assert!(bot.load_state(Parameters(slot(4))).is_err(), "empty slot");
    let saved = bot.save_state(Parameters(slot(4))).expect("save slot 4").0;
    assert_eq!(
      saved.path,
      save_file(&rom_path, "agent", "ss4").to_string_lossy()
    );
    assert!(saved.bytes > 0);
    let listed = tokio::runtime::Builder::new_current_thread()
      .build()
      .expect("runtime")
      .block_on(bot.list_states(Parameters(sid)))
      .expect("list")
      .0;
    assert_eq!(listed.slots, vec![4]);
    bot.load_state(Parameters(slot(4))).expect("load slot 4");

    std::fs::remove_dir_all(&dir).expect("clean up");
  }

  #[test]
  fn reset_keeps_battery_ram() {
    let dir = std::env::temp_dir()
      .join(format!("spelpojk-reset-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    // MBC1 + RAM + battery, 8 KiB of RAM.
    let rom = rom_with_header(0x03, 0x02);
    let mut engine = Engine::new(rom.clone()).expect("valid test ROM");
    engine.write(0x0000, 0x0A);
    engine.write(0xA000, 0x5A);
    engine.write(0xC000, 0x5A);
    let bot = GameBot {
      registry: Rc::new(RefCell::new(Registry::default())),
    };
    let sid = || SessionRef {
      session: "t".to_string(),
    };
    let session = Session {
      engine,
      rom,
      rom_path: dir.join("bat.gb"),
      scope: "agent".to_string(),
      battery_flushed: 0,
    };
    bot.install("t", session).expect("install");
    tokio::runtime::Builder::new_current_thread()
      .build()
      .expect("runtime")
      .block_on(bot.reset(Parameters(sid())))
      .expect("reset");

    let (battery, work) = bot
      .with_session(&sid(), |s| {
        s.engine.write(0x0000, 0x0A);
        Ok((s.engine.read(0xA000), s.engine.read(0xC000)))
      })
      .expect("read RAM");
    assert_eq!(battery, 0x5A, "battery RAM survives a power cycle");
    assert_eq!(work, 0x00, "work RAM does not");

    std::fs::remove_dir_all(&dir).expect("clean up");
  }

  #[test]
  fn start_game_resumes_the_scopes_battery_file() {
    let dir = std::env::temp_dir()
      .join(format!("spelpojk-start-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let rom_path = dir.join("bat.gb");
    // MBC1 + RAM + battery, 8 KiB of RAM.
    std::fs::write(&rom_path, rom_with_header(0x03, 0x02)).expect("write ROM");
    std::fs::write(dir.join("bat-agent.sav"), [0x77]).expect("write battery");

    let bot = GameBot {
      registry: Rc::new(RefCell::new(Registry::default())),
    };
    let sid = || SessionRef {
      session: "t".to_string(),
    };
    tokio::runtime::Builder::new_current_thread()
      .build()
      .expect("runtime")
      .block_on(bot.start_game(Parameters(StartGameParams {
        rom: rom_path.to_string_lossy().into_owned(),
        scope: "agent".to_string(),
        sid: sid(),
      })))
      .expect("start_game");

    let restored = bot
      .with_session(&sid(), |s| {
        s.engine.write(0x0000, 0x0A);
        Ok(s.engine.read(0xA000))
      })
      .expect("read RAM");
    assert_eq!(restored, 0x77, "the scope's battery file was not resumed");

    std::fs::remove_dir_all(&dir).expect("clean up");
  }

  fn tap(button: ButtonName, frames: u32) -> Action {
    Action {
      button: Some(button),
      frames,
      verify: None,
    }
  }

  fn wait(frames: u32) -> Action {
    Action {
      button: None,
      frames,
      verify: None,
    }
  }

  fn verified(frames: u32, memory: Memory) -> Action {
    Action {
      button: None,
      frames,
      verify: Some(memory),
    }
  }

  fn bit(button: Button) -> u8 {
    1u8 << (button as u8)
  }

  #[test]
  fn a_tap_holds_its_button_for_its_frames() {
    let schedule =
      plan(&[vec![tap(ButtonName::A, 3), wait(2), tap(ButtonName::B, 1)]])
        .expect("valid schedule");
    let (a, b) = (bit(Button::A), bit(Button::B));
    assert_eq!(schedule.masks, vec![a, a, a, 0, 0, b]);
  }

  #[test]
  fn lanes_run_together_and_their_masks_union() {
    let schedule = plan(&[
      vec![tap(ButtonName::Right, 4)],
      vec![tap(ButtonName::B, 2), tap(ButtonName::A, 2)],
    ])
    .expect("valid schedule");
    let (r, b, a) = (bit(Button::Right), bit(Button::B), bit(Button::A));
    assert_eq!(schedule.masks, vec![r | b, r | b, r | a, r | a]);
  }

  #[test]
  fn the_schedule_is_as_long_as_its_longest_lane() {
    let schedule =
      plan(&[vec![wait(5)], vec![tap(ButtonName::Start, 2)]]).expect("valid");
    let start = bit(Button::Start);
    assert_eq!(schedule.masks, vec![start, start, 0, 0, 0]);
  }

  #[test]
  fn frames_and_buttons_decode_with_their_defaults_and_spellings() {
    let action: Action =
      serde_json::from_str(r#"{"button": "A"}"#).expect("valid");
    assert_eq!((action.button, action.frames), (Some(ButtonName::A), 6));
    let wait: Action = serde_json::from_str("{}").expect("valid");
    assert_eq!((wait.button, wait.frames), (None, 6));
    let lower: ButtonName = serde_json::from_str(r#""start""#).expect("valid");
    assert_eq!(lower, ButtonName::Start);
    let upper: ButtonName = serde_json::from_str(r#""Start""#).expect("valid");
    assert_eq!(upper, ButtonName::Start);
    assert!(serde_json::from_str::<Action>(r#"{"key": "A"}"#).is_err());
  }

  #[test]
  fn adjacent_presses_of_one_button_in_a_lane_are_refused() {
    let err = plan(&[vec![tap(ButtonName::A, 6), tap(ButtonName::A, 6)]])
      .expect_err("the game would see one press");
    assert!(matches!(
      err,
      ScheduleError::SameButtonAdjacent {
        lane: 0,
        action: 1,
        button: "A"
      }
    ));
  }

  #[test]
  fn a_wait_or_another_lane_separates_presses_of_one_button() {
    plan(&[vec![tap(ButtonName::A, 6), wait(1), tap(ButtonName::A, 6)]])
      .expect("a wait separates them");
    plan(&[vec![tap(ButtonName::A, 6)], vec![tap(ButtonName::A, 6)]])
      .expect("lanes may press the same button together");
  }

  #[test]
  fn malformed_schedules_are_refused_before_anything_runs() {
    assert!(matches!(plan(&[]), Err(ScheduleError::NoLanes)));
    assert!(matches!(
      plan(&[vec![]]),
      Err(ScheduleError::EmptyLane { lane: 0 })
    ));
    assert!(matches!(
      plan(&[vec![wait(0)]]),
      Err(ScheduleError::ZeroFrames { lane: 0, action: 0 })
    ));
  }

  #[test]
  fn schedules_over_the_frame_and_action_caps_are_refused() {
    assert!(matches!(
      plan(&[vec![wait(MAX_FRAMES_PER_CALL + 1)]]),
      Err(ScheduleError::TooLong { .. })
    ));
    let many = vec![wait(1); MAX_ACTIONS + 1];
    assert!(matches!(
      plan(&[many]),
      Err(ScheduleError::TooManyActions { count: 257 })
    ));
  }

  #[test]
  fn a_run_counts_frames_and_says_why_it_ended() {
    let mut engine = Engine::new(test_rom()).expect("valid test ROM");
    let schedule = plan(&[
      vec![tap(ButtonName::A, 3)],
      vec![wait(1), tap(ButtonName::B, 2)],
    ])
    .expect("valid");
    let run = run_plan(&mut engine, &schedule, None, None).expect("runs");
    assert_eq!(run.frames, 3);
    assert_eq!(run.stopped_by, "end");
  }

  #[test]
  fn until_pc_stops_at_the_first_frame_boundary_that_matches() {
    let mut probe = Engine::new(test_rom()).expect("valid test ROM");
    run_one_frame(&mut probe);
    let pc = probe.cpu_regs().pc();

    let mut engine = Engine::new(test_rom()).expect("valid test ROM");
    let schedule = plan(&[vec![wait(50)]]).expect("valid");
    let run = run_plan(&mut engine, &schedule, Some(Until::Pc { pc }), None)
      .expect("runs");
    assert_eq!(run.frames, 1);
    assert_eq!(run.stopped_by, "pc");
  }

  #[test]
  fn a_failed_capture_still_releases_the_held_buttons() {
    let mut engine = Engine::new(test_rom()).expect("valid test ROM");
    let schedule = plan(&[vec![tap(ButtonName::A, 3)]]).expect("valid");
    // The capture directory does not exist, so the first frame's PNG write
    // fails after A has been applied.
    let missing = std::env::temp_dir()
      .join(format!("spelpojk-no-such-dir-{}", std::process::id()))
      .join("frames");
    assert!(run_plan(&mut engine, &schedule, None, Some(&missing)).is_err());
    // Select the action buttons (P15 low): bit 0 is A, and it reads low
    // while A is held.
    engine.write(0xFF00, 0x10);
    assert_eq!(engine.read(0xFF00) & 0x01, 0x01, "A was left held");
  }

  #[test]
  fn bad_arguments_are_invalid_params_and_faults_are_internal() {
    use rmcp::model::ErrorCode;
    assert_eq!(
      check_slot(SLOTS).err().map(|e| e.code),
      Some(ErrorCode::INVALID_PARAMS)
    );
    assert_eq!(
      check_scope("../etc").err().map(|e| e.code),
      Some(ErrorCode::INVALID_PARAMS)
    );
    assert_eq!(err("disk full").code, ErrorCode::INTERNAL_ERROR);
  }

  #[test]
  fn start_game_refuses_a_rom_over_the_cap_before_reading_it() {
    let dir = std::env::temp_dir()
      .join(format!("spelpojk-cap-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let rom_path = dir.join("huge.gb");
    // A sparse file one byte over the cap: only its length is checked.
    std::fs::File::create(&rom_path)
      .and_then(|f| f.set_len(MAX_ROM_BYTES + 1))
      .expect("sparse ROM");

    let bot = GameBot {
      registry: Rc::new(RefCell::new(Registry::default())),
    };
    let refused = tokio::runtime::Builder::new_current_thread()
      .build()
      .expect("runtime")
      .block_on(bot.start_game(Parameters(StartGameParams {
        rom: rom_path.to_string_lossy().into_owned(),
        scope: "agent".to_string(),
        sid: SessionRef {
          session: "t".to_string(),
        },
      })))
      .err()
      .expect("an oversized ROM is refused");
    assert_eq!(refused.code, rmcp::model::ErrorCode::INVALID_PARAMS);
    let cap = format!("{MAX_ROM_BYTES}-byte cap");
    assert!(refused.message.contains(&cap), "{}", refused.message);

    std::fs::remove_dir_all(&dir).expect("clean up");
  }

  // ---- Memory conditions: `until` and `verify` -------------------------------

  /// Build an `UntilWire` literal: the flat record's six fields, in order.
  fn wire(
    pc: Option<u16>,
    magic: Option<bool>,
    address: Option<u16>,
    op: Option<MemoryOp>,
    value: Option<u8>,
    frames: Option<u8>,
  ) -> UntilWire {
    UntilWire {
      pc,
      magic,
      address,
      op,
      value,
      frames,
    }
  }

  fn none_wire() -> UntilWire {
    wire(None, None, None, None, None, None)
  }

  #[test]
  fn a_memory_until_eq_fires_on_the_first_completed_boundary() {
    let mut engine = Engine::new(test_rom()).expect("valid test ROM");
    engine.write(0xC000, 0x2A);
    let schedule = plan(&[vec![wait(10)]]).expect("valid");
    let until = Some(Until::Memory(Memory {
      address: 0xC000,
      op: MemoryOp::Eq,
      value: Some(0x2A),
      frames: None,
    }));
    let run = run_plan(&mut engine, &schedule, until, None).expect("runs");
    assert_eq!(run.frames, 1);
    assert_eq!(run.stopped_by, "memory");
    assert_eq!(run.byte, Some(0x2A));
    assert!(run.verify_failed.is_none());
  }

  #[test]
  fn a_memory_until_that_never_fires_runs_to_the_end_and_still_reports_the_byte()
   {
    let mut engine = Engine::new(test_rom()).expect("valid test ROM");
    engine.write(0xC000, 0x2A);
    let schedule = plan(&[vec![wait(5)]]).expect("valid");
    // The byte sits at 0x2A, so "differs from 0x2A" never holds.
    let until = Some(Until::Memory(Memory {
      address: 0xC000,
      op: MemoryOp::Ne,
      value: Some(0x2A),
      frames: None,
    }));
    let run = run_plan(&mut engine, &schedule, until, None).expect("runs");
    assert_eq!(run.frames, 5);
    assert_eq!(run.stopped_by, "end");
    assert_eq!(run.byte, Some(0x2A));
  }

  #[test]
  fn changed_fires_on_a_byte_that_mutates_itself() {
    // DIV is the bus's self-mutating byte: every completed frame adds 274
    // timer counts, more than a full 256-count cycle, so the high byte the
    // read returns always moves. The engine's first frame starts inside
    // vblank and completes almost at once, so the first boundary that moves
    // DIV is at most the second one.
    let mut engine = Engine::new(test_rom()).expect("valid test ROM");
    let schedule = plan(&[vec![wait(10)]]).expect("valid");
    let until = Some(Until::Memory(Memory {
      address: 0xFF04,
      op: MemoryOp::Changed,
      value: None,
      frames: None,
    }));
    let run = run_plan(&mut engine, &schedule, until, None).expect("runs");
    assert!(run.frames <= 2, "fires early: {run:?}");
    assert_eq!(run.stopped_by, "memory");
    assert!(run.byte.is_some());
  }

  #[test]
  fn a_decided_verify_is_never_re_decided_by_later_frames() {
    let mut engine = Engine::new(test_rom()).expect("valid test ROM");
    // The span verifies that DIV changes and passes at its last frame.
    // DIV's byte advances ~18 per frame (274 timer counts mod 256) and is
    // back at its baseline within ~14 frames, inside the following wait:
    // a span re-decided there would fail retroactively. Once decided, a
    // span is never sampled again.
    let schedule = plan(&[vec![
      verified(
        3,
        Memory {
          address: 0xFF04,
          op: MemoryOp::Changed,
          value: None,
          frames: None,
        },
      ),
      wait(300),
    ]])
    .expect("valid");
    let run = run_plan(&mut engine, &schedule, None, None).expect("runs");
    assert_eq!(run.frames, 303);
    assert_eq!(run.stopped_by, "end");
    assert!(run.verify_failed.is_none());
  }

  #[test]
  fn stable_fires_on_exactly_its_frame_count_of_quiet_boundaries() {
    let mut engine = Engine::new(test_rom()).expect("valid test ROM");
    engine.write(0xC000, 0x5A);
    let schedule = plan(&[vec![wait(10)]]).expect("valid");
    let until = Some(Until::Memory(Memory {
      address: 0xC000,
      op: MemoryOp::Stable,
      value: None,
      frames: Some(3),
    }));
    let run = run_plan(&mut engine, &schedule, until, None).expect("runs");
    assert_eq!(run.frames, 3, "the baseline plus 3 quiet boundaries");
    assert_eq!(run.stopped_by, "memory");
    assert_eq!(run.byte, Some(0x5A));
  }

  #[test]
  fn stable_never_fires_on_a_byte_that_keeps_moving() {
    let mut engine = Engine::new(test_rom()).expect("valid test ROM");
    let schedule = plan(&[vec![wait(20)]]).expect("valid");
    let until = Some(Until::Memory(Memory {
      address: 0xFF04,
      op: MemoryOp::Stable,
      value: None,
      frames: Some(3),
    }));
    let run = run_plan(&mut engine, &schedule, until, None).expect("runs");
    assert_eq!(run.frames, 20);
    assert_eq!(run.stopped_by, "end");
  }

  #[test]
  fn frames_without_vblank_are_never_sampling_boundaries() {
    let mut engine = Engine::new(test_rom()).expect("valid test ROM");
    // LCDC bit 7 clear: the LCD stays off and no frame ever completes. The
    // zero sled never rewrites LCDC, so it stays off for the whole run.
    engine.write(0xFF40, 0x0F);
    engine.write(0xC000, 0x2A);
    let completed_before = engine.frames_completed();
    // The until byte matches, but nothing is ever sampled, so it cannot
    // fire; the verified condition mismatches, but it is never decided —
    // the documented behavior for a span whose frames never complete.
    let schedule = plan(&[vec![verified(
      20,
      Memory {
        address: 0xC000,
        op: MemoryOp::Eq,
        value: Some(0x99),
        frames: None,
      },
    )]])
    .expect("valid");
    let until = Some(Until::Memory(Memory {
      address: 0xC000,
      op: MemoryOp::Eq,
      value: Some(0x2A),
      frames: None,
    }));
    let run = run_plan(&mut engine, &schedule, until, None).expect("runs");
    assert_eq!(run.frames, 20);
    assert_eq!(run.lcd_off_frames, 20);
    assert_eq!(engine.frames_completed(), completed_before);
    assert_eq!(run.stopped_by, "end");
    assert!(run.verify_failed.is_none());
    assert_eq!(run.byte, Some(0x2A));
  }

  #[test]
  fn a_deferred_verify_is_decided_at_the_next_completed_frame() {
    let mut engine = Engine::new(lcd_toggle_rom()).expect("valid test ROM");
    engine.write(0xC000, 0x00);
    // The verified span covers frames 3-7, entirely inside the ROM's LCD-off
    // window: its last frame never completes, so the decision defers to the
    // first completed frame after the span — when the LCD is back on, which
    // the trailing wait reaches. The byte read there can include effects of
    // later actions; nothing else here touches it, so the failure names the
    // span with both bytes at $00.
    let schedule = plan(&[vec![
      wait(3),
      verified(
        5,
        Memory {
          address: 0xC000,
          op: MemoryOp::Eq,
          value: Some(0x2A),
          frames: None,
        },
      ),
      wait(20),
    ]])
    .expect("valid");
    let run = run_plan(&mut engine, &schedule, None, None).expect("runs");
    assert_eq!(run.stopped_by, "verify");
    assert!(run.frames > 7, "decided after the span's end: {run:?}");
    assert!(run.lcd_off_frames >= 5, "the span sat in the off window");
    assert_eq!(
      run.verify_failed,
      Some(VerifyFail {
        lane: 0,
        action: 1,
        observed: 0x00,
        baseline: 0x00
      })
    );
  }

  #[test]
  fn a_failed_verify_stops_the_call_and_names_its_place() {
    let mut engine = Engine::new(test_rom()).expect("valid test ROM");
    engine.write(0xC000, 0x11);
    engine.write(0xC001, 0x22);
    // Lane 1, action 0: expects 0x2A but finds 0x11.
    let schedule = plan(&[
      vec![wait(2)],
      vec![verified(
        1,
        Memory {
          address: 0xC000,
          op: MemoryOp::Eq,
          value: Some(0x2A),
          frames: None,
        },
      )],
    ])
    .expect("valid");
    let run = run_plan(&mut engine, &schedule, None, None).expect("runs");
    assert_eq!(run.stopped_by, "verify");
    assert_eq!(run.frames, 1);
    assert_eq!(
      run.verify_failed,
      Some(VerifyFail {
        lane: 1,
        action: 0,
        observed: 0x11,
        baseline: 0x11
      })
    );
  }

  #[test]
  fn a_changed_verify_fails_when_the_byte_never_moves() {
    let mut engine = Engine::new(test_rom()).expect("valid test ROM");
    engine.write(0xC000, 0x37);
    let schedule = plan(&[vec![verified(
      4,
      Memory {
        address: 0xC000,
        op: MemoryOp::Changed,
        value: None,
        frames: None,
      },
    )]])
    .expect("valid");
    let run = run_plan(&mut engine, &schedule, None, None).expect("runs");
    assert_eq!(run.stopped_by, "verify");
    assert_eq!(run.frames, 4);
    assert_eq!(
      run.verify_failed,
      Some(VerifyFail {
        lane: 0,
        action: 0,
        observed: 0x37,
        baseline: 0x37
      })
    );
  }

  #[test]
  fn a_held_verify_passes_and_the_schedule_runs_on() {
    let mut engine = Engine::new(test_rom()).expect("valid test ROM");
    engine.write(0xC000, 0x2A);
    let schedule = plan(&[vec![
      verified(
        3,
        Memory {
          address: 0xC000,
          op: MemoryOp::Eq,
          value: Some(0x2A),
          frames: None,
        },
      ),
      wait(2),
    ]])
    .expect("valid");
    let run = run_plan(&mut engine, &schedule, None, None).expect("runs");
    assert_eq!(run.frames, 5);
    assert_eq!(run.stopped_by, "end");
    assert!(run.verify_failed.is_none());
  }

  #[test]
  fn each_verified_action_carries_its_own_baseline_and_index() {
    let mut engine = Engine::new(test_rom()).expect("valid test ROM");
    engine.write(0xC000, 0x2A); // what the first action expects
    engine.write(0xC001, 0x07); // what the second action finds instead
    let schedule = plan(&[vec![
      verified(
        2,
        Memory {
          address: 0xC000,
          op: MemoryOp::Eq,
          value: Some(0x2A),
          frames: None,
        },
      ),
      verified(
        3,
        Memory {
          address: 0xC001,
          op: MemoryOp::Eq,
          value: Some(0x2A),
          frames: None,
        },
      ),
    ]])
    .expect("valid");
    let run = run_plan(&mut engine, &schedule, None, None).expect("runs");
    // The first span (frames 0-1) passes; the second (frames 2-4) is
    // decided at frame 4.
    assert_eq!(run.frames, 5);
    assert_eq!(run.stopped_by, "verify");
    assert_eq!(
      run.verify_failed,
      Some(VerifyFail {
        lane: 0,
        action: 1,
        observed: 0x07,
        baseline: 0x07
      })
    );
  }

  #[test]
  fn an_until_fire_on_the_same_boundary_as_a_verify_failure_reports_both() {
    let mut engine = Engine::new(test_rom()).expect("valid test ROM");
    engine.write(0xC000, 0x2A); // until watches this: fires at frame 0
    engine.write(0xC001, 0x00); // verify watches this: fails at frame 0
    let schedule = plan(&[vec![verified(
      1,
      Memory {
        address: 0xC001,
        op: MemoryOp::Eq,
        value: Some(0x2A),
        frames: None,
      },
    )]])
    .expect("valid");
    let until = Some(Until::Memory(Memory {
      address: 0xC000,
      op: MemoryOp::Eq,
      value: Some(0x2A),
      frames: None,
    }));
    let run = run_plan(&mut engine, &schedule, until, None).expect("runs");
    assert_eq!(run.frames, 1);
    assert_eq!(run.stopped_by, "memory", "until takes the stop reason");
    assert_eq!(
      run.verify_failed,
      Some(VerifyFail {
        lane: 0,
        action: 0,
        observed: 0x00,
        baseline: 0x00
      })
    );
  }

  #[test]
  fn buttons_are_released_when_verify_stops_the_call() {
    let mut engine = Engine::new(test_rom()).expect("valid test ROM");
    engine.write(0xC000, 0x00);
    // A stays held through frames 1-4 of lane 0 while lane 1's verify
    // fails at frame 0 and stops the call.
    let schedule = plan(&[
      vec![tap(ButtonName::A, 5)],
      vec![verified(
        1,
        Memory {
          address: 0xC000,
          op: MemoryOp::Eq,
          value: Some(0x2A),
          frames: None,
        },
      )],
    ])
    .expect("valid");
    let run = run_plan(&mut engine, &schedule, None, None).expect("runs");
    assert_eq!(run.stopped_by, "verify");
    assert_eq!(run.frames, 1);
    // Select the action buttons (P15 low): bit 0 is A, and it reads high
    // once released.
    engine.write(0xFF00, 0x10);
    assert_eq!(engine.read(0xFF00) & 0x01, 0x01, "A was left held");
  }

  #[test]
  fn memory_conditions_check_their_companions() {
    let ok = |op: MemoryOp, value: Option<u8>, frames: Option<u8>| {
      Memory {
        address: 0xC000,
        op,
        value,
        frames,
      }
      .check()
    };
    assert!(ok(MemoryOp::Eq, Some(1), None).is_ok());
    assert!(ok(MemoryOp::Ne, Some(1), None).is_ok());
    assert!(ok(MemoryOp::Changed, None, None).is_ok());
    assert!(ok(MemoryOp::Stable, None, Some(1)).is_ok());
    assert!(
      ok(MemoryOp::Eq, None, None)
        .unwrap_err()
        .contains("requires value")
    );
    assert!(
      ok(MemoryOp::Eq, Some(1), Some(2))
        .unwrap_err()
        .contains("takes no frames")
    );
    assert!(ok(MemoryOp::Ne, Some(1), Some(2)).is_err());
    assert!(ok(MemoryOp::Changed, Some(1), None).is_err());
    assert!(ok(MemoryOp::Changed, None, Some(1)).is_err());
    assert!(
      ok(MemoryOp::Stable, None, None)
        .unwrap_err()
        .contains("requires frames")
    );
    assert!(
      ok(MemoryOp::Stable, None, Some(0))
        .unwrap_err()
        .contains("at least 1")
    );
    assert!(
      ok(MemoryOp::Stable, Some(1), Some(1))
        .unwrap_err()
        .contains("takes no value")
    );
  }

  #[test]
  fn the_until_wire_accepts_one_form_and_names_each_mistake() {
    assert!(matches!(
      resolve_until(wire(Some(0x123), None, None, None, None, None)),
      Ok(Some(Until::Pc { pc: 0x123 }))
    ));
    assert!(matches!(
      resolve_until(wire(None, Some(true), None, None, None, None)),
      Ok(Some(Until::Magic))
    ));
    assert!(matches!(
      resolve_until(wire(None, Some(false), None, None, None, None)),
      Err(ScheduleError::MagicFalse)
    ));
    let problem = |w: UntilWire| match resolve_until(w) {
      Err(ScheduleError::BadUntil { problem }) => problem,
      other => panic!("expected a BadUntil, got {other:?}"),
    };
    assert!(problem(none_wire()).contains("needs a form"));
    assert!(
      problem(wire(Some(1), Some(true), None, None, None, None))
        .contains("exactly one form")
    );
    // A PC plus memory fields is still two forms.
    assert!(
      problem(wire(
        Some(1),
        None,
        Some(0xC000),
        Some(MemoryOp::Changed),
        None,
        None
      ))
      .contains("exactly one form")
    );
    assert!(
      problem(wire(None, None, Some(0xC000), None, None, None))
        .contains("needs address and op")
    );
    assert!(
      problem(wire(None, None, None, Some(MemoryOp::Eq), None, None))
        .contains("needs address and op")
    );
    assert!(
      problem(wire(
        None,
        None,
        Some(0xC000),
        Some(MemoryOp::Eq),
        None,
        None
      ))
      .contains("requires value")
    );
    assert!(
      problem(wire(
        None,
        None,
        Some(0xC000),
        Some(MemoryOp::Stable),
        None,
        Some(0)
      ))
      .contains("at least 1")
    );
    assert!(matches!(
      resolve_until(wire(
        None,
        None,
        Some(0xC000),
        Some(MemoryOp::Eq),
        Some(0x2A),
        None
      )),
      Ok(Some(Until::Memory(m)))
        if m.address == 0xC000 && m.op == MemoryOp::Eq && m.value == Some(0x2A)
    ));
  }

  #[test]
  fn spans_record_each_actions_range_lane_major() {
    let memory = Memory {
      address: 0xC000,
      op: MemoryOp::Eq,
      value: Some(1),
      frames: None,
    };
    let schedule = plan(&[
      vec![wait(3), verified(2, memory)],
      vec![tap(ButtonName::A, 5)],
    ])
    .expect("valid");
    assert_eq!(
      schedule.spans,
      vec![
        Span {
          lane: 0,
          action: 0,
          start: 0,
          end: 2,
          verify: None
        },
        Span {
          lane: 0,
          action: 1,
          start: 3,
          end: 4,
          verify: Some(memory)
        },
        Span {
          lane: 1,
          action: 0,
          start: 0,
          end: 4,
          verify: None
        },
      ]
    );
  }

  #[test]
  fn a_bad_verify_names_its_lane_and_action() {
    let bad = Memory {
      address: 0xC000,
      op: MemoryOp::Stable,
      value: None,
      frames: None,
    };
    assert!(matches!(
      plan(&[vec![wait(1), verified(1, bad)]]),
      Err(ScheduleError::BadVerify {
        lane: 0,
        action: 1,
        ..
      })
    ));
    assert!(matches!(
      plan(&[vec![wait(1)], vec![verified(1, bad)]]),
      Err(ScheduleError::BadVerify {
        lane: 1,
        action: 0,
        ..
      })
    ));
  }

  #[test]
  fn actions_and_until_decode_from_their_wire_shapes() {
    let action: Action = serde_json::from_str(
      r#"{"button":"A","frames":3,"verify":{"address":49152,"op":"eq","value":42}}"#,
    )
    .expect("decodes");
    assert_eq!(
      action.verify,
      Some(Memory {
        address: 0xC000,
        op: MemoryOp::Eq,
        value: Some(0x2A),
        frames: None
      })
    );
    // `verify` and `frames` default away.
    let plain: Action =
      serde_json::from_str(r#"{"button":"A"}"#).expect("decodes with defaults");
    assert_eq!(plain.frames, 6);
    assert!(plain.verify.is_none());
    // Unknown fields are refused, on the action and on its verify.
    assert!(
      serde_json::from_str::<Action>(r#"{"button":"A","nope":1}"#).is_err()
    );
    assert!(
      serde_json::from_str::<Action>(
        r#"{"frames":1,"verify":{"address":1,"op":"eq","value":1,"nope":2}}"#
      )
      .is_err()
    );
    // The op spelling is lowercase.
    assert!(
      serde_json::from_str::<Action>(
        r#"{"frames":1,"verify":{"address":1,"op":"EQ","value":1}}"#
      )
      .is_err()
    );
    // The until wire decodes flat, then resolves into a memory condition.
    let params: InputParams = serde_json::from_str(
      r#"{"actions":[[{"frames":1}]],"until":{"address":49152,"op":"changed"}}"#,
    )
    .expect("decodes");
    assert!(matches!(
      resolve_until(params.until.expect("until present")),
      Ok(Some(Until::Memory(m))) if m.op == MemoryOp::Changed
    ));
    // A flat record with two forms still decodes; resolve names the clash.
    assert!(matches!(
      resolve_until(
        serde_json::from_str::<UntilWire>(r#"{"pc":1,"magic":true}"#)
          .expect("flat decode")
      ),
      Err(ScheduleError::BadUntil { .. })
    ));
    // Unknown until fields are refused at decode.
    assert!(serde_json::from_str::<UntilWire>(r#"{"pc":1,"nope":2}"#).is_err());
  }
}
