//! The engine: owns the devices, runs the tick loops, and is the host-facing API.

use std::fmt::Write as _;

use thiserror::Error;

use crate::apu::ApuSaveState;
use crate::cartridge::CartridgeSaveState;
use crate::cpu::CpuSaveState;
use crate::joypad::JoypadSaveState;
use crate::mem::MemorySaveState;
use crate::ppu::PpuSaveState;
use crate::serial::SerialSaveState;
use crate::timer::TimerSaveState;

use crate::apu::APU;
use crate::apu::APUOptions;
use crate::bus::Bus;
use crate::cartridge::Cartridge;
use crate::cartridge::CartridgeHeader;
use crate::cartridge::{
  CartridgeError, ColorGameBoy, MapperState, RealTimeClock,
};
use crate::cpu::CPU;
use crate::joypad::Button;
use crate::joypad::Joypad;
use crate::mem::Memory;
use crate::ppu::PPU;
use crate::serial::Serial;
use crate::timer::Timer;
use std::borrow::Cow;

pub struct Engine {
  cpu: CPU,
  ppu: PPU,
  joypad: Joypad,
  apu: APU,
  timer: Timer,
  serial: Serial,
  cartridge: Cartridge<'static>,
  mem: Memory,
  mode: SystemMode,
}

#[derive(Default)]
pub struct EngineOptions {
  pub mode: Option<SystemMode>,
}

/// Which hardware the engine behaves as. Auto-detected from the ROM
/// header's CGB flag (`Engine::new`); `with_mode` overrides it, like
/// the hardware boot choice. Later CGB phases branch render, memory
/// banking and speed on this; DMG behavior is identical either way for
/// DMG paths.
#[derive(
  Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize,
)]
pub enum SystemMode {
  Dmg,
  Cgb,
}

/// Snapshot of CPU registers (see [`Engine::cpu_regs`]).
#[derive(Clone, Copy, Debug)]
pub struct CpuRegs {
  /// Program counter.
  pc: u16,
  /// Stack pointer.
  sp: u16,
  /// Accumulator.
  a: u8,
  /// Flags (`Z N H C` in bits 7-4).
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
  /// CPU halted.
  halt: bool,
}

impl CpuRegs {
  /// The `pc` register.
  #[inline]
  pub fn pc(&self) -> u16 {
    self.pc
  }

  /// The `sp` register.
  #[inline]
  pub fn sp(&self) -> u16 {
    self.sp
  }

  /// The `a` register.
  #[inline]
  pub fn a(&self) -> u8 {
    self.a
  }

  /// The `f` register.
  #[inline]
  pub fn f(&self) -> u8 {
    self.f
  }

  /// The `b` register.
  #[inline]
  pub fn b(&self) -> u8 {
    self.b
  }

  /// The `c` register.
  #[inline]
  pub fn c(&self) -> u8 {
    self.c
  }

  /// The `d` register.
  #[inline]
  pub fn d(&self) -> u8 {
    self.d
  }

  /// The `e` register.
  #[inline]
  pub fn e(&self) -> u8 {
    self.e
  }

  /// The `h` register.
  #[inline]
  pub fn h(&self) -> u8 {
    self.h
  }

  /// The `l` register.
  #[inline]
  pub fn l(&self) -> u8 {
    self.l
  }

  /// The `ime` register.
  #[inline]
  pub fn ime(&self) -> bool {
    self.ime
  }

  /// The `halt` register.
  #[inline]
  pub fn halt(&self) -> bool {
    self.halt
  }
}

impl Engine {
  /// Builds an engine from a ROM image.
  ///
  /// # Panics
  ///
  /// Panics if the ROM header is invalid.
  pub fn new(rom: impl Into<Cow<'static, [u8]>>) -> Self {
    Self::try_new(rom).expect("failed to build cartridge")
  }

  /// Fallible constructor: validates the ROM header (mapper, sizes,
  /// checksum) instead of panicking. Hosts that must stay panic-free
  /// across FFI (e.g. wasm) use this.
  ///
  /// # Errors
  ///
  /// Returns [`CartridgeError`] when the ROM has no valid header.
  pub fn try_new(
    rom: impl Into<Cow<'static, [u8]>>,
  ) -> Result<Self, CartridgeError> {
    Self::try_new_with_options(rom, &EngineOptions::default())
  }

  /// Builds an engine from a ROM image with explicit options.
  /// # Errors
  ///
  /// Returns [`CartridgeError`] when the ROM has no valid header.
  pub fn try_new_with_options(
    rom: impl Into<Cow<'static, [u8]>>,
    opts: &EngineOptions,
  ) -> Result<Self, CartridgeError> {
    let cartridge = Cartridge::try_new(rom)?;

    let mode = opts.mode.unwrap_or_else(|| match cartridge.header().cgb() {
      ColorGameBoy::NotSupported => SystemMode::Dmg,
      ColorGameBoy::Supported | ColorGameBoy::Required => SystemMode::Cgb,
    });

    Ok(Self {
      cpu: CPU::new_in_mode(mode),
      ppu: PPU::new(),
      joypad: Joypad::new(),
      apu: APU::new(APUOptions { mode }),
      timer: Timer::new(),
      serial: Serial::new(),
      cartridge,
      mem: Memory::new_in_mode(mode),
      mode,
    })
  }

  /// The hardware mode this engine behaves as.
  pub fn mode(&self) -> SystemMode {
    self.mode
  }

  /// Snapshot of CPU registers for debuggers (read-only, no side
  /// effects). Powers the desktop TUI's register pane.
  pub fn cpu_regs(&self) -> CpuRegs {
    CpuRegs {
      pc: self.cpu.pc,
      sp: self.cpu.sp,
      a: self.cpu.a,
      f: self.cpu.f.bits(),
      b: self.cpu.b,
      c: self.cpu.c,
      d: self.cpu.d,
      e: self.cpu.e,
      h: self.cpu.h,
      l: self.cpu.l,
      ime: self.cpu.ime,
      halt: self.cpu.halt,
    }
  }

  pub fn header(&self) -> CartridgeHeader<'_> {
    self.cartridge.header()
  }

  /// Install the wall clock driving MBC3's RTC (hosts with their own
  /// time source; a no-op for mappers without an RTC).
  pub fn set_clock(&mut self, clock: Box<dyn RealTimeClock>) {
    self.cartridge.set_clock(clock);
  }

  pub fn tick_cycles(&mut self, cycles_to_run: u64) -> u64 {
    let Self {
      cpu,
      ppu,
      joypad,
      apu,
      timer,
      serial,
      cartridge,
      mem,
      ..
    } = self;

    let mut cycles_advanced = 0;

    while cycles_advanced < cycles_to_run {
      // One instruction per iteration, reported in whole M-cycles and
      // expanded to T-cycles for the subsystems. The bus borrows end
      // with the call, freeing the devices to tick.
      let cycles = cpu.tick(&mut Bus {
        joypad,
        apu,
        timer,
        serial,
        cartridge,
        mem,
      });
      // Double speed halves the T-cycles an M-cycle occupies, so the
      // master-clock subsystems see less time per instruction while
      // the CPU executes twice as many. The timer hangs off the CPU
      // clock, so it takes the scaled count.
      let speed = mem.speed();
      let t = cycles.as_t(speed);

      apu.tick(t);
      timer.tick(t.cpu_scaled(speed), mem);
      ppu.tick(t, mem);

      // HDMA HBlank pacing: drain one sixteen-byte block the PPU entered.
      // The engine does it, not the PPU, so the source may be ROM/SRAM
      // (the bus, which the PPU lacks). One block per detected HBlank.
      if mem.hdma_hblank_pending() {
        mem.clear_hdma_hblank_pending();
        // Advance the source and destination by one block each drain, so a
        // multi-block run copies contiguous regions rather than overwriting
        // the same sixteen bytes.
        let (src, dst) = mem.hdma_block();
        // Overflow past VRAM stops the transfer early (Pan Docs).
        if dst.wrapping_add(16) > 0xA000 {
          mem.finish_gdma();
        } else {
          for j in 0..16u16 {
            let byte = Bus {
              joypad,
              apu,
              timer,
              serial,
              cartridge,
              mem,
            }
            .read(src.wrapping_add(j));
            mem.write(dst.wrapping_add(j), byte);
          }
          mem.advance_hdma_block();
        }
      }

      cycles_advanced += u64::from(t.0);
    }

    cycles_advanced
  }

  /// Trace up to `count` instructions from the current PC, printing each
  /// one with its mnemonic, size in M-cycles, and a register snapshot.
  /// Interrupt dispatches are flagged with a `-> <vector>` annotation, and
  /// an infinite loop (a repeated PC+SP state) is detected and reported.
  ///
  /// Returns the trace as text, one line per instruction, so the caller
  /// decides where it goes: the core writes nothing itself. Intended for the
  /// `save_state trace` CLI so a stuck or halted CPU can be watched step by
  /// step. Reads the opcode/operands through a short-lived
  /// read-only bus borrow, then executes one instruction via the mutable
  /// bus. Stops early on a HALT stall (no pending interrupt) or a detected
  /// loop rather than printing thousands of repeated lines.
  pub fn trace_instructions(&mut self, count: usize) -> String {
    let Self {
      cpu,
      joypad,
      apu,
      timer,
      serial,
      cartridge,
      mem,
      ..
    } = self;

    // The five interrupt vectors ($40/$48/$50/$58/$60). A PC landing here
    // without matching the just-executed instruction's natural fallthrough
    // means an interrupt was serviced.
    const VECTORS: [u16; 5] = [0x0040, 0x0048, 0x0050, 0x0058, 0x0060];

    let mut out = String::new();

    // Track (PC, SP) states to detect infinite loops.
    let mut seen: Vec<(u16, u16)> = Vec::new();

    for _ in 0..count {
      let pc_start = cpu.pc;

      // Decode the instruction we are about to run so we can label it.
      // Read the opcode and operands through a read-only bus borrow, then
      // drop it before the mutable tick below.
      let op = Bus {
        joypad,
        apu,
        timer,
        serial,
        cartridge,
        mem,
      }
      .read(pc_start);
      let o1 = Bus {
        joypad,
        apu,
        timer,
        serial,
        cartridge,
        mem,
      }
      .read(pc_start.wrapping_add(1));
      let o2 = Bus {
        joypad,
        apu,
        timer,
        serial,
        cartridge,
        mem,
      }
      .read(pc_start.wrapping_add(2));
      let instr = crate::instr::Instruction::decode(op, [o1, o2]);

      let iflag = Bus {
        joypad,
        apu,
        timer,
        serial,
        cartridge,
        mem,
      }
      .read(0xFF0F);
      let ie = Bus {
        joypad,
        apu,
        timer,
        serial,
        cartridge,
        mem,
      }
      .read(0xFFFF);
      let pending = iflag & ie & 0x1F;

      // HALT stall: with no pending interrupt the CPU burns one M-cycle per
      // tick without moving PC -- an infinite hang. Report and stop rather
      // than printing the same line forever.
      if cpu.halt && pending == 0 {
        let _ = writeln!(
          out,
          "{:>4}: HALT (stalled, no pending interrupt) IF={:02X} IE={:02X}",
          pc_start, iflag, ie
        );
        break;
      }

      let ime_before = cpu.ime;
      let cycles = cpu.tick(&mut Bus {
        joypad,
        apu,
        timer,
        serial,
        cartridge,
        mem,
      });

      let pc_end = cpu.pc;
      let sp_end = cpu.sp;
      let fallthrough = pc_start.wrapping_add(u16::from(instr.size()));
      // IME was set and the PC jumped to a vector without matching the
      // instruction's natural fallthrough -> an interrupt was serviced.
      let interrupted =
        ime_before && pc_end != fallthrough && VECTORS.contains(&pc_end);

      let _ = writeln!(
        out,
        "{:>04X}: {:<22} {:>3}cyc  A={:02X} F={:02X} BC={:04X} DE={:04X} HL={:04X} SP={:04X} IME={} HALT={} IF={:02X} IE={:02X}{}",
        pc_start,
        instr,
        cycles.0,
        cpu.a,
        cpu.f.bits(),
        (u16::from(cpu.b) << 8) | u16::from(cpu.c),
        (u16::from(cpu.d) << 8) | u16::from(cpu.e),
        (u16::from(cpu.h) << 8) | u16::from(cpu.l),
        sp_end,
        cpu.ime,
        cpu.halt,
        iflag,
        ie,
        if interrupted {
          format!("   <-- INT -> {:04X}", pc_end)
        } else {
          String::new()
        },
      );

      // Loop detection: a repeated (PC, SP) means we are stuck.
      if seen.contains(&(pc_start, sp_end)) {
        let _ = writeln!(
          out,
          "  [LOOP: PC={:04X} SP={:04X} seen before]",
          pc_start, sp_end
        );
        break;
      }
      seen.push((pc_start, sp_end));
    }
    out
  }

  pub fn take_serial(&mut self) -> Box<[u8]> {
    let mut out = Vec::new();
    self.serial.take_output_into(&mut out);
    out.into()
  }

  /// Drain mixed stereo audio (44.1 kHz `i16`, L,R interleaved)
  /// accumulated since the last call. Frontends call this once per frame
  /// (~735 frames).
  pub fn take_audio(&mut self) -> Box<[i16]> {
    self.apu.take_samples().into()
  }

  /// Borrow pending stereo audio (L,R interleaved) without draining.
  /// Copy out what is needed, then release with
  /// [`Engine::consume_audio`]. Steady-state cost is one host copy and
  /// no core allocation (the APU buffer persists and is bounded).
  pub fn audio_buffer(&self) -> &[i16] {
    self.apu.audio_buffer()
  }

  /// Pending stereo frames (pairs) in [`Engine::audio_buffer`].
  pub fn audio_frames_available(&self) -> usize {
    self.apu.audio_buffer().len() / 2
  }

  /// Drop the first `frames` pending stereo frames (saturates).
  /// Pairs with [`Engine::audio_buffer`].
  pub fn consume_audio(&mut self, frames: usize) {
    self.apu.consume_samples(frames);
  }

  pub fn framebuffer(&self) -> &[u16] {
    self.ppu.framebuffer()
  }

  /// The last complete frame, as BGR555 words (160x144, row-major).
  ///
  /// **This is the buffer hosts present.** It only changes at a frame
  /// boundary, so reading it at any instant yields one whole frame — which
  /// [`Engine::framebuffer`] does not guarantee.
  ///
  /// `framebuffer` returns the buffer the PPU is still drawing into, so
  /// mid-frame it holds a vertical split of the new frame over the tail of
  /// the previous one. Anything that blits it can tear.
  pub fn completed_frame(&self) -> &[u16] {
    self.ppu.completed_frame()
  }

  /// Completed frames since power-on. One advance means a new whole frame
  /// is in [`Engine::completed_frame`].
  pub fn frames_completed(&self) -> u64 {
    self.ppu.vblanks()
  }

  /// Advance emulation until the PPU finishes a frame, or until
  /// `max_cycles` elapse, whichever comes first. Returns the T-cycles
  /// actually run.
  ///
  /// This is the hook a host uses to present without tearing: it returns at
  /// the boundary, where [`Engine::completed_frame`] has just been swapped
  /// in as a whole frame, instead of at whatever instant a wall-clock budget
  /// happened to run out.
  ///
  /// The bound matters because there is nothing to wait for when the LCD is
  /// off — the PPU neither renders nor publishes, so waiting for a frame
  /// would never return. Map-load fades do exactly that, and a host calling
  /// this without a bound would hang.
  pub fn tick_to_vblank(&mut self, max_cycles: u64) -> u64 {
    let Self {
      cpu,
      ppu,
      joypad,
      apu,
      timer,
      serial,
      cartridge,
      mem,
      ..
    } = self;

    // One past the current count: the *next* boundary. Starting a tick while
    // already inside VBlank therefore waits for the following frame rather
    // than returning immediately with a half-drawn one.
    let target = ppu.vblanks().wrapping_add(1);
    let mut run = 0u64;
    while run < max_cycles {
      // With the LCD off there is no VBlank to reach; leave immediately so
      // the caller regains control instead of spinning.
      if !ppu.lcd_on(mem) {
        break;
      }
      // Same one-instruction clock as `tick_cycles`, inlined so the borrow
      // split above still holds.
      let cycles = cpu.tick(&mut Bus {
        joypad,
        apu,
        timer,
        serial,
        cartridge,
        mem,
      });
      let speed = mem.speed();
      let t = cycles.as_t(speed);

      apu.tick(t);
      timer.tick(t.cpu_scaled(speed), mem);
      ppu.tick(t, mem);

      if mem.hdma_hblank_pending() {
        mem.clear_hdma_hblank_pending();
        let (src, dst) = mem.hdma_block();
        if dst.wrapping_add(16) > 0xA000 {
          mem.finish_gdma();
        } else {
          for j in 0..16u16 {
            let byte = Bus {
              joypad,
              apu,
              timer,
              serial,
              cartridge,
              mem,
            }
            .read(src.wrapping_add(j));
            mem.write(dst.wrapping_add(j), byte);
          }
          mem.advance_hdma_block();
        }
      }

      run += u64::from(t.0);
      if ppu.vblanks() == target {
        break;
      }
    }
    run
  }

  /// Host input: press or release a joypad button.
  pub fn set_button_pressed(&mut self, button: Button, pressed: bool) {
    self.joypad.set_pressed(button, pressed, &mut self.mem);
  }

  /// Host write to any address: routed through the bus so device
  /// side effects (mapper regs, APU, timer, joypad select) apply,
  /// exactly as for CPU writes.
  pub fn write(&mut self, address: u16, value: u8) {
    let Self {
      joypad,
      apu,
      timer,
      serial,
      cartridge,
      mem,
      ..
    } = self;
    Bus {
      joypad,
      apu,
      timer,
      serial,
      cartridge,
      mem,
    }
    .write(address, value);
  }

  /// Cartridge RAM snapshot for hosts that persist it themselves
  /// (browser storage, save-state slots, files). Empty without a
  /// battery. Filesystem-free: the portable path every frontend uses.
  /// See the desktop crate for file-backed wrappers.
  pub fn save_battery_bytes(&self) -> Box<[u8]> {
    if self.cartridge.has_battery() {
      self.cartridge.ram_bytes().to_vec().into()
    } else {
      Vec::new().into()
    }
  }

  /// Restore cartridge RAM from a snapshot. Short snapshots zero-pad
  /// the remainder; overlong ones truncate. No-op without a battery.
  pub fn load_battery_bytes(&mut self, data: &[u8]) {
    if self.cartridge.has_battery() {
      self.cartridge.load_ram(data);
    }
  }

  /// Rumble motor state (MBC5 rumble carts only). Frontends poll
  /// this per frame and drive host haptics.
  pub fn rumble(&self) -> bool {
    self.cartridge.rumble()
  }

  /// Magic breakpoints hit so far. `ld b,b` is a no-op real code never
  /// emits, so test suites use it to say "the run is over, read the
  /// registers". Reported rather than acted on: the core holds no
  /// opinion about what the registers mean.
  pub fn debug_magic_breakpoints(&self) -> u64 {
    self.cpu.magic
  }

  /// Live mapper bank selection for debuggers (see [`MapperState`]).
  /// Powers the desktop TUI's cartridge pane.
  pub fn debug_mapper(&self) -> MapperState {
    self.cartridge.debug_state()
  }

  pub fn read(&mut self, address: u16) -> u8 {
    let Self {
      joypad,
      apu,
      timer,
      serial,
      cartridge,
      mem,
      ..
    } = self;
    Bus {
      joypad,
      apu,
      timer,
      serial,
      cartridge,
      mem,
    }
    .read(address)
  }
}

// ---------------------------------------------------------------------------
// Save states
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct SaveState {
  cpu: CpuSaveState,
  ppu: PpuSaveState,
  timer: TimerSaveState,
  apu: ApuSaveState,
  serial: SerialSaveState,
  joypad: JoypadSaveState,
  memory: MemorySaveState,
  cartridge: CartridgeSaveState,
  mode: SystemMode,
}

// ---------------------------------------------------------------------------
// Serialization
// ---------------------------------------------------------------------------

/// Failure to encode or decode a save state.
#[derive(Error, Debug)]
pub enum SaveStateError {
  /// The buffer is shorter than the fixed envelope.
  #[error("save state too short: {len} bytes, need at least {needed}")]
  TooShort {
    /// Length of the buffer offered.
    len: usize,
    /// Bytes the envelope needs.
    needed: usize,
  },
  /// The envelope's magic is not ours.
  #[error("bad save state magic {magic:#010X}, expected {expected:#010X}")]
  BadMagic {
    /// Magic read from the buffer.
    magic: u32,
    /// The magic this build writes.
    expected: u32,
  },
  /// The state was written by an incompatible version of the format.
  #[error("unsupported save state version {found}, expected {expected}")]
  UnsupportedVersion {
    /// Version read from the buffer.
    found: u32,
    /// The version this build writes and reads.
    expected: u32,
  },
  /// The envelope's length field disagrees with the buffer's size. This is
  /// what catches a truncated or over-long blob before the decoder starts.
  #[error(
    "save state length mismatch: header declares {declared} bytes, buffer holds {len}"
  )]
  LengthMismatch {
    /// Body length the header declares.
    declared: usize,
    /// Body length actually present.
    len: usize,
  },
  /// The body did not decode.
  #[error("save state failed to decode: {0}")]
  Decode(#[from] postcard::Error),
  /// The body failed to encode.
  #[error("save state failed to encode: {0}")]
  Encode(postcard::Error),
}

/// Wire format: a fixed envelope, then a `postcard`-encoded [`SaveState`].
/// The envelope stays hand-rolled on purpose. Postcard's format is not
/// self-describing, so a state written by a different build of the core can
/// decode into garbage that only shows up as a crash much later; the magic,
/// the version, and the length each catch one class of that. The length in
/// particular lets a corrupt or truncated blob be rejected before the
/// decoder starts, rather than half-way through a struct.
const SAVE_STATE_MAGIC: u32 = 0x5356_4156; // "SAVE"
const SAVE_STATE_VERSION: u32 = 1;
/// magic (4) + version (4) + body length (4).
const ENVELOPE_LEN: usize = 12;

impl SaveState {
  /// Encode this state and append it to `out`.
  ///
  /// Appending, rather than returning a fresh buffer, lets a frontend keep
  /// one allocation across saves — a save state is roughly half a megabyte,
  /// and the emulated frame rate makes per-save allocation measurable. The
  /// `postcard` body extends the caller's `Vec` in place, so the buffer's
  /// capacity is reused and only grows when a state is larger than the
  /// previous one.
  ///
  /// # Panics
  ///
  /// Panics if the encoded body exceeds 4 GiB, which no Game Boy state can
  /// reach: the envelope stores its length in a `u32`.
  ///
  /// # Errors
  ///
  /// Returns [`SaveStateError::Encode`] if the state cannot be encoded.
  pub fn save_into(&self, out: &mut Vec<u8>) -> Result<(), SaveStateError> {
    out.clear();
    out.reserve(ENVELOPE_LEN);
    out.extend_from_slice(&SAVE_STATE_MAGIC.to_le_bytes());
    out.extend_from_slice(&SAVE_STATE_VERSION.to_le_bytes());
    // Body length backfilled below; the placeholder reserves the field.
    let len_at = out.len();
    out.extend_from_slice(&0u32.to_le_bytes());

    let body = std::mem::take(out);
    let body =
      postcard::to_extend(self, body).map_err(SaveStateError::Encode)?;
    *out = body;
    // The body is everything the placeholder pushed past.
    let body_len = out.len() - (len_at + 4);
    let body_len =
      u32::try_from(body_len).expect("save state body fits in 4 GiB");
    out[len_at..len_at + 4].copy_from_slice(&body_len.to_le_bytes());
    Ok(())
  }

  /// Decode a save state from `buf`, which must be a buffer written by
  /// [`SaveState::save_into`].
  ///
  /// Borrows the input: the only allocations are the snapshot's own owned
  /// fields (APU audio buffer, serial output, cartridge RAM).
  ///
  /// # Errors
  ///
  /// Returns a [`SaveStateError`] variant when the buffer is not one of
  /// ours, was written by an incompatible version, disagrees with its own
  /// length field, or does not decode.
  pub fn load_from_bytes(buf: &[u8]) -> Result<Self, SaveStateError> {
    if buf.len() < ENVELOPE_LEN {
      return Err(SaveStateError::TooShort {
        len: buf.len(),
        needed: ENVELOPE_LEN,
      });
    }
    let magic = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
    if magic != SAVE_STATE_MAGIC {
      return Err(SaveStateError::BadMagic {
        magic,
        expected: SAVE_STATE_MAGIC,
      });
    }
    let version = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]);
    if version != SAVE_STATE_VERSION {
      return Err(SaveStateError::UnsupportedVersion {
        found: version,
        expected: SAVE_STATE_VERSION,
      });
    }
    let declared =
      u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]) as usize;
    let len = buf.len() - ENVELOPE_LEN;
    if declared != len {
      return Err(SaveStateError::LengthMismatch { declared, len });
    }
    Ok(postcard::from_bytes::<Self>(&buf[ENVELOPE_LEN..])?)
  }
}

impl Engine {
  /// Snapshot the whole engine: every device that affects execution
  /// determinism, through its own `snapshot()` method.
  ///
  /// Each device owns its snapshot shape, so this stays a list of calls
  /// rather than a field-by-field copy, and adding a device to the engine
  /// means adding one line here plus a `snapshot` on that device.
  pub fn save_state(&self) -> SaveState {
    // The live mapper register state (ROM/RAM bank, RTC, ...), tagged by
    // which mapper implements it. Only the active one is Some, which is
    // what the restore below matches on.
    SaveState {
      cpu: self.cpu.snapshot(),
      ppu: self.ppu.snapshot(),
      timer: self.timer.snapshot(),
      apu: self.apu.snapshot(),
      serial: self.serial.snapshot(),
      joypad: self.joypad.snapshot(),
      memory: self.mem.snapshot(),
      cartridge: self.cartridge.snapshot(),
      mode: self.mode,
    }
  }

  /// Restore from a snapshot produced by [`Engine::save_state`].
  ///
  /// Takes the state by value: restoring consumes it, and the two owned
  /// buffers in it (the APU's pending audio and the serial output queue)
  /// move into the engine rather than being copied.
  ///
  /// # Panics
  ///
  /// Panics if the snapshot was taken from an engine in a different
  /// hardware mode: that means it is not a snapshot of this machine, and
  /// restoring it would leave the two disagreeing about what they are.
  pub fn load_state(&mut self, state: SaveState) {
    assert_eq!(
      state.mode, self.mode,
      "save state mode {:?} does not match engine mode {:?}",
      state.mode, self.mode
    );
    self.cpu.restore(&state.cpu);
    self.ppu.restore(&state.ppu);
    self.timer.restore(&state.timer);
    self.apu.restore(state.apu);
    self.serial.restore(state.serial);
    self.joypad.restore(&state.joypad);
    self.mem.restore(&state.memory);
    self.cartridge.restore_snapshot(state.cartridge);
    self.mode = state.mode;
  }
}

#[cfg(test)]
mod save_state_tests {
  use super::*;

  /// A ROM the header validator accepts: mapper None, 32 KiB, no battery,
  /// header checksum fixed up. Same shape the opcode-flag tests use.
  fn test_rom() -> Vec<u8> {
    let mut rom = vec![0u8; 32 * 1024];
    rom[0x0143] = 0xC0; // CGB required
    rom[0x0147] = 0x00; // Mapper None
    rom[0x0148] = 0x00; // 32 KiB
    rom[0x0149] = 0x00; // no cartridge RAM
    let mut checksum: u8 = 0;
    for &b in &rom[0x0134..=0x014C] {
      checksum = checksum.wrapping_sub(b).wrapping_sub(1);
    }
    rom[0x014D] = checksum;
    rom
  }

  fn engine() -> Engine {
    Engine::new(test_rom())
  }

  /// The round trip must reproduce the engine bit for bit, not merely
  /// "close enough": a snapshot that loses state is how a restored game
  /// diverges from the one it was taken from. Comparing the encoded bytes
  /// checks every device at once without reaching into their fields.
  #[test]
  fn save_and_restore_round_trips() {
    let mut emu = engine();
    emu.tick_cycles(154 * 456 * 30);

    let mut buf = Vec::new();
    emu.save_state().save_into(&mut buf).expect("encode");
    let after = SaveState::load_from_bytes(&buf).expect("decode");

    let mut restored = engine();
    restored.load_state(after);
    let mut again = Vec::new();
    restored.save_state().save_into(&mut again).expect("encode");
    assert_eq!(buf, again);
  }

  /// `save_into` reuses the caller's allocation rather than growing a new
  /// buffer per save: a second save must not reallocate.
  #[test]
  fn save_into_reuses_the_callers_capacity() {
    let mut emu = engine();
    emu.tick_cycles(154 * 456);

    let mut buf = Vec::new();
    emu.save_state().save_into(&mut buf).expect("encode");
    let cap = buf.capacity();
    let len = buf.len();

    emu.save_state().save_into(&mut buf).expect("encode");
    assert_eq!(buf.len(), len);
    assert!(buf.capacity() >= cap);
  }

  /// The envelope is what stops a buffer from some other source (or a
  /// truncated file) being fed to the decoder.
  #[test]
  fn garbage_is_rejected() {
    assert!(matches!(
      SaveState::load_from_bytes(&[0u8; 4]),
      Err(SaveStateError::TooShort { .. })
    ));
    let mut buf = vec![0u8; 12];
    buf[0] = 0xFF; // right size, wrong magic
    assert!(matches!(
      SaveState::load_from_bytes(&buf),
      Err(SaveStateError::BadMagic { .. })
    ));
  }

  /// A version bump must be refused rather than silently mis-decoded.
  #[test]
  fn a_newer_version_is_refused() {
    let emu = engine();
    let mut buf = Vec::new();
    emu.save_state().save_into(&mut buf).expect("encode");
    // Version 1 is the only one this writes; anything else must be refused.
    buf[4] = 2;
    assert!(matches!(
      SaveState::load_from_bytes(&buf),
      Err(SaveStateError::UnsupportedVersion { .. })
    ));
  }

  /// The length field catches a truncated body before decoding starts.
  #[test]
  fn a_truncated_body_is_caught() {
    let emu = engine();
    let mut buf = Vec::new();
    emu.save_state().save_into(&mut buf).expect("encode");
    buf.truncate(buf.len() / 2);
    assert!(matches!(
      SaveState::load_from_bytes(&buf),
      Err(SaveStateError::LengthMismatch { .. })
    ));
  }

  /// Restoring a snapshot onto an engine in the other hardware mode must be
  /// refused, not silently half-applied.
  #[test]
  fn the_hardware_mode_is_checked_on_restore() {
    let state = engine().save_state();
    assert_eq!(state.mode, SystemMode::Cgb);

    let mut dmg_rom = test_rom();
    dmg_rom[0x0143] = 0x00; // DMG
    let mut checksum: u8 = 0;
    for &b in &dmg_rom[0x0134..=0x014C] {
      checksum = checksum.wrapping_sub(b).wrapping_sub(1);
    }
    dmg_rom[0x014D] = checksum;
    let mut dmg = Engine::new(dmg_rom);
    assert_eq!(dmg.mode(), SystemMode::Dmg);

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
      dmg.load_state(state);
    }));
    assert!(result.is_err(), "a CGB snapshot must not restore onto DMG");
  }
}
