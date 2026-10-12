//! `spelpojk-mcp` — a headless MCP server that drives the `spelpojk` Game Boy core.
//!
//! It exposes a deterministic, frame-addressable tool set to an AI agent so it
//! can play games and hunt bugs:
//!
//! - `start_game`    — load a ROM into a named session (opens or replaces it)
//! - `reset`         — cold-boot the session's ROM again
//! - `info`          — system mode, frame counter, mapper state, magic breakpoints
//! - `input`         — play a schedule of button presses and waits, as lanes
//!   of actions. The only tool that advances the emulator. Optionally stops
//!   early at a PC or magic breakpoint, and captures a PNG per frame
//! - `screenshot`    — capture the last completed frame to a temp-dir PNG, return its path
//! - `read_memory`   — peek a range of the address space (bus-routed: WRAM,
//!   VRAM, OAM, palettes, cartridge RAM all readable here)
//! - `write_memory`  — poke bytes through the bus
//! - `serial`        — drain the serial output queue (test ROMs report here)
//! - `save_state`    — snapshot internal state under a key
//! - `load_state`    — restore a state by key
//! - `list_states`   — list saved state keys
//! - `battery_save`  — persist cartridge RAM to a `.sav` file
//! - `battery_load`  — restore cartridge RAM from a `.sav` file
//! - `dump`          — dump CPU registers (debugging)
//! - `list_sessions` — list open sessions
//! - `close_session` — drop a session's engine, ROM and save states
//!
//! Several games run at once: every tool takes an optional `session` name
//! (omitted = "default"), and each session has its own engine, ROM and save
//! states. Sessions are opened by `start_game` and closed by `close_session`.
//!
//! The engine is frame-driven: one frame is 154 lines x 456 T-cycles = 70224
//! cycles, which at the 4.19 MHz DMG clock is ~16.7 ms (59.7 Hz). Only `input`
//! runs frames. It applies each frame's buttons at the frame boundary, and
//! releases everything when the call returns, so no button stays held between
//! calls. Stepping uses `tick_to_vblank`, so a "frame" is a true frame boundary
//! even in CGB double-speed mode.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use rmcp::{
  ServerHandler,
  handler::server::wrapper::{Json, Parameters},
  schemars::JsonSchema,
  serde::Serialize,
  serve_server, tool, tool_handler, tool_router,
};
use serde::Deserialize;
use spelpojk::{Button, Engine, SaveState};

const FRAME_CYCLES: u64 = 154 * 456;
/// `tick_to_vblank` budget per frame. Generous: a frame is `FRAME_CYCLES` at
/// single speed, and the loop breaks at the vblank boundary anyway.
const VBLANK_BUDGET: u64 = 2 * FRAME_CYCLES;
/// Longest run one `step`, `step_until` or `record` call may ask for: 10,000
/// frames, about 2 min 47 s of game time. Longer runs are split across calls.
const MAX_FRAMES_PER_CALL: u32 = 10_000;
/// Max bytes a single `read_memory`/`write_memory` call may touch.
const MAX_MEMORY_OPS: usize = 0x400;
/// Session used when a call omits `session`. Single-game callers all land here.
const DEFAULT_SESSION: &str = "default";
/// Max concurrently open sessions. `start_game` refuses past this instead of
/// evicting, so an agent never loses a game it is still driving.
const MAX_SESSIONS: usize = 8;
/// Max total save-state bytes one session may hold (a state is ~0.17-0.5 MB).
const MAX_STATE_BYTES: usize = 64 << 20;

/// Build an MCP error response from a human-readable message.
fn err(msg: impl std::fmt::Display) -> rmcp::ErrorData {
  rmcp::ErrorData::internal_error(msg.to_string(), None)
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
    let mut writer = encoder
      .write_header()
      .map_err(PngError::Header)?;
    writer
      .write_image_data(&rgb)
      .map_err(PngError::Data)?;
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
}

/// An action after validation: the button it holds, if any, and its length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Resolved {
  button: Option<Button>,
  frames: u32,
}

/// A validated schedule, ready to run.
#[derive(Debug, PartialEq, Eq)]
struct Plan {
  /// Each lane's actions, with defaults applied.
  lanes: Vec<Vec<Resolved>>,
  /// Each lane's length in frames.
  lane_frames: Vec<u32>,
  /// Buttons held on each frame of the schedule, as a mask: bit `i` is
  /// `ALL_BUTTONS[i]`. The schedule's duration is this vector's length.
  masks: Vec<u8>,
}

/// Validate a schedule and paint it onto a per-frame mask. Pure: nothing runs.
fn plan(actions: &[Vec<Action>]) -> Result<Plan, ScheduleError> {
  if actions.is_empty() {
    return Err(ScheduleError::NoLanes);
  }
  let count: usize = actions.iter().map(Vec::len).sum();
  if count > MAX_ACTIONS {
    return Err(ScheduleError::TooManyActions { count });
  }
  let mut lanes = Vec::with_capacity(actions.len());
  let mut lane_frames = Vec::with_capacity(actions.len());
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
      resolved.push(Resolved {
        button: action.button.map(ButtonName::button),
        frames: action.frames,
      });
      total += u64::from(action.frames);
    }
    if total > u64::from(MAX_FRAMES_PER_CALL) {
      return Err(ScheduleError::TooLong { frames: total });
    }
    lane_frames.push(
      u32::try_from(total).expect("lane length checked against the frame cap"),
    );
    lanes.push(resolved);
  }

  // Paint each lane onto the frame mask, from its own cursor. The schedule
  // is as long as its longest lane.
  let duration = lane_frames.iter().copied().max().unwrap_or(0) as usize;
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
  Ok(Plan {
    lanes,
    lane_frames,
    masks,
  })
}

/// A set of buttons changing state on one frame boundary.
#[derive(Serialize, JsonSchema)]
struct Edge {
  /// Frame boundary within this call: 0 is before the first frame.
  frame: u32,
  /// Buttons that changed state at this boundary, in the schema's spelling.
  buttons: Vec<&'static str>,
}

/// One action as it ran, with defaults filled in.
#[derive(Serialize, JsonSchema)]
struct ResolvedAction {
  /// Button held, or null for a wait.
  button: Option<&'static str>,
  /// Frames the action occupies.
  frames: u32,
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

/// Record which buttons went down and up at one boundary.
fn record_edges(
  frame: u32,
  held: u8,
  want: u8,
  pressed: &mut Vec<Edge>,
  released: &mut Vec<Edge>,
) {
  let names = |mask: u8| -> Vec<&'static str> {
    ALL_BUTTONS
      .iter()
      .enumerate()
      .filter(|(index, _)| mask & (1u8 << index) != 0)
      .map(|(_, button)| button_name(*button))
      .collect()
  };
  let down = want & !held;
  let up = held & !want;
  if down != 0 {
    pressed.push(Edge {
      frame,
      buttons: names(down),
    });
  }
  if up != 0 {
    released.push(Edge {
      frame,
      buttons: names(up),
    });
  }
}

/// Run one frame. Returns whether the LCD was on: with it off no vblank ever
/// fires, so the frame is spent as one frame's worth of cycles instead.
fn run_one_frame(engine: &mut Engine) -> bool {
  // LCDC bit 7 is the LCD enable.
  let lcd_on = engine.read(0xFF40) & 0x80 != 0;
  if lcd_on {
    engine.tick_to_vblank(VBLANK_BUDGET);
  } else {
    engine.tick_cycles(FRAME_CYCLES);
  }
  lcd_on
}

/// What running a plan did.
struct Run {
  frames: u32,
  stopped_by: &'static str,
  lcd_off_frames: u32,
  pressed: Vec<Edge>,
  released: Vec<Edge>,
}

/// Run a plan on one engine. Before each frame the buttons for that frame are
/// applied; after it, `until` is checked and `capture` (if set) gets a PNG.
/// Anything still held is released at the end, so nothing stays down.
fn run_plan(
  engine: &mut Engine,
  plan: &Plan,
  until: Option<Until>,
  capture: Option<&Path>,
) -> Result<Run, rmcp::ErrorData> {
  let magic_base = engine.debug_magic_breakpoints();
  let mut held = 0u8;
  let mut pressed = Vec::new();
  let mut released = Vec::new();
  let mut lcd_off_frames = 0u32;
  let mut frames = 0u32;
  let mut stopped_by = "end";
  for (frame, &want) in (0u32..).zip(&plan.masks) {
    record_edges(frame, held, want, &mut pressed, &mut released);
    apply_buttons(engine, held, want);
    held = want;
    if !run_one_frame(engine) {
      lcd_off_frames += 1;
    }
    frames += 1;
    if let Some(dir) = capture {
      let png = framebuffer_to_png(engine.completed_frame()).map_err(err)?;
      let path = dir.join(format!("frame-{frame:04}.png"));
      std::fs::write(&path, &png)
        .map_err(|e| err(format!("write {}: {e}", path.display())))?;
    }
    match until {
      Some(Until::Pc { pc }) if engine.cpu_regs().pc() == pc => {
        stopped_by = "pc";
        break;
      }
      Some(Until::Magic { .. })
        if engine.debug_magic_breakpoints() > magic_base =>
      {
        stopped_by = "magic";
        break;
      }
      _ => {}
    }
  }
  if held != 0 {
    record_edges(frames, held, 0, &mut pressed, &mut released);
    apply_buttons(engine, held, 0);
  }
  Ok(Run {
    frames,
    stopped_by,
    lcd_off_frames,
    pressed,
    released,
  })
}

/// One running game: its engine, the ROM bytes (for `reset`), and its keyed
/// save states. Save-state keys are per session, so two games can both use
/// "level-3" without colliding.
struct Session {
  engine: Engine,
  rom: Vec<u8>,
  states: HashMap<String, Vec<u8>>,
}

/// Whether a save of `new_len` bytes under `key` keeps the session within its
/// budget. Re-saving an existing key replaces it, so its old size is not counted.
fn state_fits(
  states: &HashMap<String, Vec<u8>>,
  key: &str,
  new_len: usize,
) -> bool {
  let others: usize = states
    .iter()
    .filter(|(k, _)| k.as_str() != key)
    .map(|(_, v)| v.len())
    .sum();
  others + new_len <= MAX_STATE_BYTES
}

impl Session {
  fn state_bytes(&self) -> usize {
    self.states.values().map(Vec::len).sum()
  }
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
  registry: RefCell<Registry>,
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
  #[serde(flatten)]
  sid: SessionRef,
}

#[derive(Serialize, JsonSchema)]
struct StartGameResult {
  /// Session the game was loaded into.
  session: String,
  /// Title from the ROM header.
  title: String,
  /// ROM size in bytes.
  size: u64,
  /// CGB flag from the header: `Dmg`, `Compatible` or `Required`.
  cgb: String,
  /// Cartridge mapper from the header.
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
  /// Key under which to store the snapshot (e.g. "level-3" or "index:7").
  key: String,
  #[serde(flatten)]
  sid: SessionRef,
}

#[derive(Serialize, JsonSchema)]
struct SaveStateResult {
  /// Key the state was saved under.
  key: String,
  /// Size of the saved state in bytes.
  bytes: u64,
}

#[derive(Serialize, JsonSchema)]
struct ListStatesResult {
  /// Keys of the session's saved states.
  keys: Vec<String>,
}

#[derive(Deserialize, JsonSchema)]
struct BatteryPathParams {
  /// Path of the `.sav` file to write/read.
  path: String,
  #[serde(flatten)]
  sid: SessionRef,
}

#[derive(Serialize, JsonSchema)]
struct BatteryResult {
  /// Path of the `.sav` file.
  path: String,
  /// Bytes written or read.
  bytes: u64,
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
  /// Completed frames in this session.
  frames_completed: u64,
  /// Bytes held by this session's save states.
  state_bytes: u64,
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
}

/// A stop condition, checked at each frame boundary. Exactly one form.
#[derive(Deserialize, JsonSchema, Clone, Copy, Debug)]
#[serde(untagged, deny_unknown_fields)]
enum Until {
  /// Stop when PC equals this address.
  Pc { pc: u16 },
  /// Stop when a magic breakpoint (`ld b,b`) runs. Must be `true`.
  Magic { magic: bool },
}

#[derive(Deserialize, JsonSchema)]
struct InputParams {
  /// The schedule: a list of lanes, each a list of actions. Lanes run at the
  /// same time from frame 0, and the actions in a lane run in order. The
  /// schedule's length is its longest lane.
  #[schemars(length(min = 1))]
  actions: Vec<Vec<Action>>,
  /// Stop early when this condition is first met. The budget is the
  /// schedule's length.
  until: Option<Until>,
  /// Directory to write one PNG per frame run, as `frame-0000.png`, and so on.
  capture: Option<String>,
  #[serde(flatten)]
  sid: SessionRef,
}

#[derive(Serialize, JsonSchema)]
struct InputResult {
  /// Frames this call ran: the schedule's length, or fewer if `until` stopped it.
  frames: u32,
  /// Why the call ended: `end` (the schedule finished), `pc`, or `magic`.
  stopped_by: String,
  /// Each lane's length in frames, in lane order.
  lane_frames: Vec<u32>,
  /// The actions as they ran, with defaults filled in, lane by lane.
  actions: Vec<Vec<ResolvedAction>>,
  /// The engine's completed-frame counter after the call. It moves only for
  /// frames run with the LCD on, so it advances by `frames - lcd_off_frames`.
  frames_completed: u64,
  /// Frames run with the LCD off. Each is spent as one frame's worth of cycles
  /// but does not advance `frames_completed`.
  lcd_off_frames: u32,
  /// Button presses across all lanes, in frame order.
  pressed: Vec<Edge>,
  /// Button releases across all lanes, in frame order.
  released: Vec<Edge>,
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
          return Err(err(format!(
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
      err(format!(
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
  /// session's previous game and save states.
  #[tool(
    name = "start_game",
    description = "Load a ROM file into a fresh emulator engine in a named session (default: \"default\"), replacing that session's game and save states. Reports the header."
  )]
  async fn start_game(
    &self,
    params: Parameters<StartGameParams>,
  ) -> Result<Json<StartGameResult>, rmcp::ErrorData> {
    let p = params.0;
    let name = p.sid.name().to_string();
    let bytes =
      std::fs::read(&p.rom).map_err(|e| err(format!("read {}: {e}", p.rom)))?;
    let size = bytes.len() as u64;
    let engine = Engine::try_new(bytes.clone())
      .map_err(|e| err(format!("invalid ROM: {e}")))?;

    // Read the header before moving the engine in, so the title/CGB flags
    // are reported from this ROM even after reset.
    let header = engine.header();
    let title = header.title().map(ToString::to_string).unwrap_or_default();
    let cgb = format!("{:?}", header.cgb());
    let mapper = format!("{:?}", header.mapper_type().map_err(err)?);
    let rom_banks = header.rom_banks().map_err(err)?;
    let ram_banks = header.ram_banks().map_err(err)?;
    let mode = format!("{:?}", engine.mode());

    self.install(
      &name,
      Session {
        engine,
        rom: bytes,
        states: HashMap::new(),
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
  /// Keyed save states are kept (they decode against the same ROM).
  #[tool(
    name = "reset",
    description = "Cold-boot the session's ROM (fresh engine, PC at $0100). Keyed save states are kept."
  )]
  async fn reset(
    &self,
    params: Parameters<SessionRef>,
  ) -> Result<Json<InfoResult>, rmcp::ErrorData> {
    self.with_session(&params.0, |s| {
      s.engine = Engine::try_new(s.rom.clone())
        .map_err(|e| err(format!("invalid ROM on reset: {e}")))?;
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
    description = "Play a schedule of button presses; the only tool that advances the emulator. `actions` is a list of lanes, each a list of actions run in order; lanes run at the same time from frame 0, so a sequence of presses belongs in one lane, and lanes are for things that happen together. An action holds `button` for `frames` (default 6, about 100 ms), or waits when `button` is omitted. The schedule's length is its longest lane, at most 10,000 frames. Two adjacent presses of the same button in one lane are an error: put a wait between them. `until` stops early at a PC or a magic breakpoint; `capture` writes a PNG per frame. Returns `frames` run (the time that passed), the button presses and releases by frame, each action as it ran, and why the call stopped. `frames_completed` moves only for frames with the LCD on; `lcd_off_frames` counts the rest."
  )]
  fn input(
    &self,
    params: Parameters<InputParams>,
  ) -> Result<Json<InputResult>, rmcp::ErrorData> {
    let p = params.0;
    let schedule = plan(&p.actions).map_err(err)?;
    if let Some(Until::Magic { magic: false }) = p.until {
      return Err(err(ScheduleError::MagicFalse));
    }
    let capture = p.capture.as_deref().map(Path::new);
    if let Some(dir) = capture {
      std::fs::create_dir_all(dir)
        .map_err(|e| err(format!("mkdir {}: {e}", dir.display())))?;
    }
    self.with_session(&p.sid, |s| {
      let run = run_plan(&mut s.engine, &schedule, p.until, capture)?;
      let actions = schedule
        .lanes
        .iter()
        .map(|lane| {
          lane
            .iter()
            .map(|action| ResolvedAction {
              button: action.button.map(button_name),
              frames: action.frames,
            })
            .collect()
        })
        .collect();
      Ok(Json(InputResult {
        frames: run.frames,
        stopped_by: run.stopped_by.to_string(),
        lane_frames: schedule.lane_frames.clone(),
        actions,
        frames_completed: s.engine.frames_completed(),
        lcd_off_frames: run.lcd_off_frames,
        pressed: run.pressed,
        released: run.released,
      }))
    })
  }

  /// Peek a range of the address space through the bus: WRAM, VRAM, OAM,
  /// palettes, cartridge RAM and ROM are all readable here. Reads have bus
  /// side effects (e.g. DIV), matching real hardware.
  #[tool(
    name = "read_memory",
    description = "Read up to 0x400 bytes from the address space (bus-routed: WRAM/VRAM/OAM/palette/cart RAM). Returns hex."
  )]
  fn read_memory(
    &self,
    params: Parameters<ReadMemoryParams>,
  ) -> Result<Json<ReadMemoryResult>, rmcp::ErrorData> {
    let p = params.0;
    if p.length == 0 || usize::from(p.length) > MAX_MEMORY_OPS {
      return Err(err(format!("length must be 1..={MAX_MEMORY_OPS:#X}")));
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
      return Err(err(format!("data must be 1..={MAX_MEMORY_OPS:#X} bytes")));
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

  /// Snapshot the engine's internal state (RAM + registers + mapper) under a
  /// key, for later reproduction.
  #[tool(
    name = "save_state",
    description = "Snapshot the engine's internal state and store it under a key for later reproduction."
  )]
  fn save_state(
    &self,
    params: Parameters<SaveStateParams>,
  ) -> Result<Json<SaveStateResult>, rmcp::ErrorData> {
    let p = params.0;
    self.with_session(&p.sid, |s| {
      let mut bytes = Vec::new();
      s.engine
        .save_state()
        .save_into(&mut bytes)
        .map_err(|e| err(format!("encode save state: {e}")))?;
      let new_len = bytes.len();
      if !state_fits(&s.states, &p.key, new_len) {
        return Err(err(format!(
          "save-state budget of {} MiB reached for this session; reuse a key or close_session",
          MAX_STATE_BYTES >> 20
        )));
      }
      s.states.insert(p.key.clone(), bytes);
      Ok(Json(SaveStateResult {
        key: p.key.clone(),
        bytes: new_len as u64,
      }))
    })
  }

  /// Restore a previously saved state by key.
  #[tool(
    name = "load_state",
    description = "Restore a saved state by key. Use list_states to see available keys."
  )]
  fn load_state(
    &self,
    params: Parameters<SaveStateParams>,
  ) -> Result<String, rmcp::ErrorData> {
    let p = params.0;
    self.with_session(&p.sid, |s| {
      let bytes = s.states.get(&p.key).ok_or_else(|| {
        err(format!(
          "no save state keyed '{}'; call save_state first",
          p.key
        ))
      })?;
      let save = SaveState::load_from_bytes(bytes)
        .map_err(|e| err(format!("decode save state: {e}")))?;
      s.engine
        .load_state(save)
        .map_err(|e| err(format!("restore save state: {e}")))?;
      Ok(p.key.clone())
    })
  }

  /// List the keys of all saved states in the session.
  #[tool(
    name = "list_states",
    description = "List the keys of all saved save states in the session."
  )]
  async fn list_states(
    &self,
    params: Parameters<SessionRef>,
  ) -> Result<Json<ListStatesResult>, rmcp::ErrorData> {
    self.with_session(&params.0, |s| {
      let mut keys: Vec<String> = s.states.keys().cloned().collect();
      keys.sort();
      Ok(Json(ListStatesResult { keys }))
    })
  }

  /// Persist the cartridge's battery-backed RAM to a `.sav` file.
  #[tool(
    name = "battery_save",
    description = "Write the cartridge's battery-backed RAM to a .sav file."
  )]
  fn battery_save(
    &self,
    params: Parameters<BatteryPathParams>,
  ) -> Result<Json<BatteryResult>, rmcp::ErrorData> {
    let p = params.0;
    let bytes = self.with_session(&p.sid, |s| {
      let bytes = s.engine.save_battery_bytes();
      if bytes.is_empty() {
        return Err(err("cartridge has no battery-backed RAM"));
      }
      Ok(bytes)
    })?;
    std::fs::write(&p.path, &bytes)
      .map_err(|e| err(format!("write {}: {e}", p.path)))?;
    Ok(Json(BatteryResult {
      path: p.path,
      bytes: bytes.len() as u64,
    }))
  }

  /// Restore the cartridge's battery-backed RAM from a `.sav` file.
  #[tool(
    name = "battery_load",
    description = "Load a .sav file into the cartridge's battery-backed RAM."
  )]
  fn battery_load(
    &self,
    params: Parameters<BatteryPathParams>,
  ) -> Result<Json<BatteryResult>, rmcp::ErrorData> {
    let p = params.0;
    let bytes = std::fs::read(&p.path)
      .map_err(|e| err(format!("read {}: {e}", p.path)))?;
    self.with_session(&p.sid, |s| {
      s.engine.load_battery_bytes(&bytes);
      Ok(())
    })?;
    Ok(Json(BatteryResult {
      path: p.path,
      bytes: bytes.len() as u64,
    }))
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
    description = "List open sessions with their completed frame count and save-state bytes."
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
          frames_completed: s.engine.frames_completed(),
          state_bytes: s.state_bytes() as u64,
        }
      })
      .collect();
    sessions.sort_by(|a, b| a.session.cmp(&b.session));
    Ok(Json(ListSessionsResult { sessions }))
  }

  /// Drop a session and everything it holds.
  #[tool(
    name = "close_session",
    description = "Close a session, dropping its engine, ROM and save states. Frees capacity for start_game."
  )]
  async fn close_session(
    &self,
    params: Parameters<SessionRef>,
  ) -> Result<Json<CloseSessionResult>, rmcp::ErrorData> {
    let name = params.0.name().to_string();
    let removed = self.registry.borrow_mut().sessions.remove(&name);
    if removed.is_none() {
      return Err(err(format!("no session '{name}'")));
    }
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
      let server = GameBot {
        registry: RefCell::new(Registry::default()),
      };
      // Stdio transport: the MCP client reads/writes JSON-RPC over our stdin/stdout.
      // `serve_server` completes the handshake and spawns the service loop;
      // `waiting` keeps this task alive until the transport closes.
      let service = serve_server(server, rmcp::transport::stdio())
        .await
        .map_err(|e| ServerError::Handshake(Box::new(e)))?;
      service.waiting().await?;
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
    let mut rom = vec![0u8; 32 * 1024];
    rom[0x0143] = 0xC0; // CGB required
    rom[0x0147] = 0x00; // mapper None
    rom[0x0148] = 0x00; // 32 KiB
    rom[0x0149] = 0x00; // no RAM
    let mut checksum: u8 = 0;
    for &b in &rom[0x0134..=0x014C] {
      checksum = checksum.wrapping_sub(b).wrapping_sub(1);
    }
    rom[0x014D] = checksum;
    rom
  }

  fn session() -> Session {
    let rom = test_rom();
    Session {
      engine: Engine::try_new(rom.clone()).expect("valid test ROM"),
      rom,
      states: HashMap::new(),
    }
  }

  #[test]
  fn session_limit_refuses_the_ninth() {
    let bot = GameBot {
      registry: RefCell::new(Registry::default()),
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
  fn state_budget_counts_other_keys_but_not_the_one_replaced() {
    let mut states = HashMap::new();
    states.insert("a".to_string(), vec![0u8; MAX_STATE_BYTES - 10]);
    // Another key that fills the budget leaves no room for a new key.
    assert!(!state_fits(&states, "b", 11));
    assert!(state_fits(&states, "b", 10));
    // Re-saving "a" replaces it, so its old bytes are free.
    assert!(state_fits(&states, "a", MAX_STATE_BYTES));
  }

  fn tap(button: ButtonName, frames: u32) -> Action {
    Action {
      button: Some(button),
      frames,
    }
  }

  fn wait(frames: u32) -> Action {
    Action {
      button: None,
      frames,
    }
  }

  fn bit(button: Button) -> u8 {
    1u8 << (button as u8)
  }

  #[test]
  fn a_tap_holds_its_button_for_its_frames() {
    let schedule = plan(&[vec![
      tap(ButtonName::A, 3),
      wait(2),
      tap(ButtonName::B, 1),
    ]])
    .expect("valid schedule");
    assert_eq!(schedule.lane_frames, vec![6]);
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
    assert_eq!(schedule.lane_frames, vec![4, 4]);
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
  fn a_run_reports_presses_and_releases_by_frame() {
    let mut engine = Engine::try_new(test_rom()).expect("valid test ROM");
    let schedule = plan(&[
      vec![tap(ButtonName::A, 3)],
      vec![wait(1), tap(ButtonName::B, 2)],
    ])
    .expect("valid");
    let run = run_plan(&mut engine, &schedule, None, None).expect("runs");
    assert_eq!(run.frames, 3);
    assert_eq!(run.stopped_by, "end");
    assert_eq!(run.pressed.len(), 2);
    assert_eq!((run.pressed[0].frame, run.pressed[0].buttons.clone()), (0, vec!["A"]));
    assert_eq!((run.pressed[1].frame, run.pressed[1].buttons.clone()), (1, vec!["B"]));
    // Both release at the end boundary, in one edge.
    assert_eq!(run.released.len(), 1);
    assert_eq!(
      (run.released[0].frame, run.released[0].buttons.clone()),
      (3, vec!["A", "B"])
    );
  }

  #[test]
  fn until_pc_stops_at_the_first_frame_boundary_that_matches() {
    let mut probe = Engine::try_new(test_rom()).expect("valid test ROM");
    run_one_frame(&mut probe);
    let pc = probe.cpu_regs().pc();

    let mut engine = Engine::try_new(test_rom()).expect("valid test ROM");
    let schedule = plan(&[vec![wait(50)]]).expect("valid");
    let run = run_plan(&mut engine, &schedule, Some(Until::Pc { pc }), None)
      .expect("runs");
    assert_eq!(run.frames, 1);
    assert_eq!(run.stopped_by, "pc");
  }
}
