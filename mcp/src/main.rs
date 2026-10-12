//! `spelpojk-mcp` — a headless MCP server that drives the `spelpojk` Game Boy core.
//!
//! It exposes a deterministic, frame-addressable tool set to an AI agent so it
//! can play games and hunt bugs:
//!
//! - `start_game`    — load a ROM into a named session (opens or replaces it)
//! - `reset`         — cold-boot the session's ROM again
//! - `info`          — system mode, frame counter, mapper state, magic breakpoints
//! - `step`          — advance N frames
//! - `step_until`    — run frames until PC hits an address, a magic
//!   breakpoint fires, or a frame budget is spent
//! - `press`         — press/release one or more buttons, optionally held N frames
//! - `screenshot`    — capture the last completed frame to a temp-dir PNG, return its path
//! - `record`        — run N frames (with an optional held button set) to a PNG sequence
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
//! cycles, which at the 4.19 MHz DMG clock is ~16.7 ms (59.7 Hz). Input is
//! sampled once per frame, so a button press only takes effect after at least
//! one `step`/`press(hold_frames)` runs while it is held. Stepping uses
//! `tick_to_vblank`, so a "frame" is a true frame boundary even in CGB
//! double-speed mode. All tools operate on this frame grain for
//! reproducibility.

use std::cell::RefCell;
use std::collections::HashMap;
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

/// A button name no tool recognises.
#[derive(Debug, thiserror::Error)]
#[error("unknown button '{0}' (valid: Up, Down, Left, Right, A, B, Select, Start)")]
struct UnknownButton(String);

/// Map a button name to the core `Button` variant. Kept in one place so every
/// tool agrees on spelling (case-insensitive, "dpad" synonyms accepted).
fn button_from_name(name: &str) -> Result<Button, UnknownButton> {
  match name.to_ascii_lowercase().as_str() {
    "right" | "r" => Ok(Button::Right),
    "left" | "l" => Ok(Button::Left),
    "up" | "u" => Ok(Button::Up),
    "down" | "d" => Ok(Button::Down),
    "a" => Ok(Button::A),
    "b" => Ok(Button::B),
    "select" => Ok(Button::Select),
    "start" => Ok(Button::Start),
    other => Err(UnknownButton(other.to_owned())),
  }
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

/// Advance `frames` frames of emulated time. With the LCD on, each frame runs
/// to its vblank boundary (correct under CGB double speed) and completes one
/// frame. With the LCD off no vblank ever fires, so each frame is spent as
/// plain cycles (one frame's worth) to keep the CPU (e.g. a map-load fade)
/// progressing; `frames_completed` does not move in that case.
/// Refuse a frame count above [`MAX_FRAMES_PER_CALL`], so one call cannot
/// stall the server for minutes.
fn check_frames(frames: u32) -> Result<(), rmcp::ErrorData> {
  if frames > MAX_FRAMES_PER_CALL {
    return Err(err(format!(
      "frames must be 0..={MAX_FRAMES_PER_CALL}; split longer runs into calls"
    )));
  }
  Ok(())
}

fn run_frames(engine: &mut Engine, frames: u32) {
  for _ in 0..frames {
    // LCDC bit 7 is the LCD enable.
    if engine.read(0xFF40) & 0x80 == 0 {
      engine.tick_cycles(FRAME_CYCLES);
    } else {
      engine.tick_to_vblank(VBLANK_BUDGET);
    }
  }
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
struct StepParams {
  /// Number of frames to advance (each runs to its vblank boundary). At most 10,000.
  frames: u32,
  #[serde(flatten)]
  sid: SessionRef,
}

#[derive(Serialize, JsonSchema)]
struct StepResult {
  frames: u32,
  frames_completed: u64,
}

#[derive(Deserialize, JsonSchema)]
struct StepUntilParams {
  /// Hard budget: stop after this many frames no matter what. At most 10,000.
  max_frames: u32,
  /// Optional: stop when PC equals this address (checked after each frame).
  pc_equals: Option<u16>,
  /// Stop when the core's magic-breakpoint counter increases (the
  /// `$0000`/`$1000`-style debug hooks the core fires).
  #[serde(default)]
  stop_on_magic: bool,
  #[serde(flatten)]
  sid: SessionRef,
}

#[derive(Serialize, JsonSchema)]
struct StepUntilResult {
  /// `magic_breakpoint` | `pc` | `max_frames`.
  reason: String,
  frames: u32,
  frames_completed: u64,
  pc: u16,
  magic_breakpoints: u64,
}

#[derive(Deserialize, JsonSchema)]
struct PressParams {
  /// Button name: Right, Left, Up, Down, A, B, Select or Start. For several
  /// buttons at once, make parallel press calls.
  button: String,
  /// `true` to press (hold down), `false` to release. With `hold_frames > 0`
  /// this pulses: apply the state, hold N frames, then flip it back.
  pressed: bool,
  /// Frames to hold the button set before flipping back. 0 = leave the
  /// buttons in `pressed` state (no timing change).
  #[serde(default)]
  hold_frames: u32,
  #[serde(flatten)]
  sid: SessionRef,
}

#[derive(Serialize, JsonSchema)]
struct PressResult {
  button: String,
  pressed: bool,
  hold_frames: u32,
  frames_completed: u64,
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
struct RecordParams {
  /// Directory to write `frame-0000.png`, `frame-0001.png`, ... into.
  path: String,
  /// Frames to run. At most 10,000.
  frames: u32,
  /// Optional button set held down for the whole recording.
  #[serde(default)]
  hold_buttons: Vec<String>,
  #[serde(flatten)]
  sid: SessionRef,
}

#[derive(Serialize, JsonSchema)]
struct RecordResult {
  dir: String,
  count: u32,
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

  /// Advance the engine by N frames. Each frame runs to its vblank
  /// boundary (correct under CGB double speed). Returns the frame counter.
  #[tool(
    name = "step",
    description = "Advance the emulator by N frames (each runs to its vblank boundary). Returns the frame counter."
  )]
  fn step(
    &self,
    params: Parameters<StepParams>,
  ) -> Result<Json<StepResult>, rmcp::ErrorData> {
    let p = params.0;
    check_frames(p.frames)?;
    let frames = p.frames;
    self.with_session(&p.sid, |s| {
      run_frames(&mut s.engine, frames);
      Ok(Json(StepResult {
        frames,
        frames_completed: s.engine.frames_completed(),
      }))
    })
  }

  /// Run frames until PC hits `pc_equals`, a magic breakpoint fires, or
  /// `max_frames` is spent. Reports which condition stopped the run.
  #[tool(
    name = "step_until",
    description = "Run frames until PC equals an address, a magic breakpoint fires, or a frame budget is spent. Returns the stop reason and PC."
  )]
  fn step_until(
    &self,
    params: Parameters<StepUntilParams>,
  ) -> Result<Json<StepUntilResult>, rmcp::ErrorData> {
    let p = params.0;
    check_frames(p.max_frames)?;
    self.with_session(&p.sid, |s| {
      let engine = &mut s.engine;
      let magic_base = engine.debug_magic_breakpoints();
      let mut ran = 0u32;
      let reason = loop {
        // Checked before running, so `max_frames: 0` runs nothing.
        if ran >= p.max_frames {
          break "max_frames";
        }
        run_frames(engine, 1);
        ran += 1;
        let pc = engine.cpu_regs().pc();
        if p.stop_on_magic && engine.debug_magic_breakpoints() > magic_base {
          break "magic_breakpoint";
        }
        if p.pc_equals == Some(pc) {
          break "pc";
        }
      };
      Ok(Json(StepUntilResult {
        reason: reason.to_string(),
        frames: ran,
        frames_completed: engine.frames_completed(),
        pc: engine.cpu_regs().pc(),
        magic_breakpoints: engine.debug_magic_breakpoints(),
      }))
    })
  }

  /// Press or release one button, optionally held for a number of frames.
  #[tool(
    name = "press",
    description = "Press or release one button, optionally held for N frames before flipping back. Deterministic frame grain."
  )]
  fn press(
    &self,
    params: Parameters<PressParams>,
  ) -> Result<Json<PressResult>, rmcp::ErrorData> {
    let p = params.0;
    let button = button_from_name(&p.button).map_err(err)?;
    self.with_session(&p.sid, |s| {
      // Apply the state, run the hold, then flip back.
      s.engine.set_button_pressed(button, p.pressed);
      if p.hold_frames > 0 {
        run_frames(&mut s.engine, p.hold_frames);
        s.engine.set_button_pressed(button, !p.pressed);
      }
      Ok(Json(PressResult {
        button: p.button.clone(),
        pressed: p.pressed,
        hold_frames: p.hold_frames,
        frames_completed: s.engine.frames_completed(),
      }))
    })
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

  /// Run N frames (optionally holding a button set) and write each frame to a
  /// PNG sequence under `path`. For video, mux the sequence with ffmpeg:
  /// `ffmpeg -i path/frame-%04d.png -c:v libx264 -pix_fmt yuv420p out.mp4`.
  #[tool(
    name = "record",
    description = "Run N frames (optionally holding buttons) and write a PNG frame sequence to a directory. Mux to video with ffmpeg afterwards."
  )]
  fn record(
    &self,
    params: Parameters<RecordParams>,
  ) -> Result<Json<RecordResult>, rmcp::ErrorData> {
    let p = params.0;
    check_frames(p.frames)?;
    // Pre-resolve held buttons once.
    let held: Result<Vec<Button>, UnknownButton> =
      p.hold_buttons.iter().map(|s| button_from_name(s)).collect();
    let held = held.map_err(err)?;

    std::fs::create_dir_all(&p.path)
      .map_err(|e| err(format!("mkdir {}: {e}", p.path)))?;
    // The session lock covers one frame at a time: the frame is copied out
    // under it, then encoded and written with no lock held, so other calls on
    // this session can run between recorded frames.
    let mut count = 0u32;
    for _ in 0..p.frames {
      let frame = self.with_session(&p.sid, |s| {
        for &b in &held {
          s.engine.set_button_pressed(b, true);
        }
        run_frames(&mut s.engine, 1);
        for &b in &held {
          s.engine.set_button_pressed(b, false);
        }
        Ok(s.engine.completed_frame().to_vec())
      })?;
      let png = framebuffer_to_png(&frame).map_err(err)?;
      let frame_path = format!("{}/frame-{:04}.png", p.path, count);
      std::fs::write(&frame_path, &png)
        .map_err(|e| err(format!("write {frame_path}: {e}")))?;
      count += 1;
    }
    Ok(Json(RecordResult {
      dir: p.path.clone(),
      count,
    }))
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
}
