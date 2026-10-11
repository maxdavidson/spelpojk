//! Portable Game Boy core: CPU, APU, PPU, timer, serial, mappers.
//!
//! # Portability contract
//!
//! This crate never touches platform I/O: no filesystem, no wall clock,
//! no audio/video devices, no environment. Everything a host owns
//! crosses the boundary as data or as an injected trait:
//!
//! - video: [`Engine::framebuffer`] (BGR555 words, read out)
//! - audio: [`Engine::take_audio`] (44.1 kHz stereo `i16`, L,R
//!   interleaved, drained), or [`Engine::audio_buffer`] +
//!   [`Engine::consume_audio`] for allocation-free host-paced reads
//! - input: [`Engine::set_button_pressed`] (pushed in)
//! - time: [`RealTimeClock`] (injected via [`Engine::set_clock`];
//!   the core default is [`FrozenClock`])
//! - persistence: [`Engine::save_battery_bytes`] /
//!   [`Engine::load_battery_bytes`] (plain bytes; files are a
//!   frontend wrapper's job)
//!

mod apu;
mod bus;
mod cartridge;
mod cpu;
pub mod instr;
mod interrupts;
mod joypad;
mod mem;
mod ppu;
pub mod save_state;
mod serial;
mod time;
mod timer;

use std::borrow::Cow;

use apu::APU;
use apu::APUOptions;
use bus::Bus;
use cartridge::Cartridge;
pub use cartridge::{
  CartridgeError, ColorGameBoy, FrozenClock, MapperState, RealTimeClock,
};
use cpu::CPU;
pub use joypad::Button;
use joypad::Joypad;
use mem::Memory;
pub use ppu::DMG_GRAY;
pub use ppu::Framebuffer;
use ppu::PPU;
pub use save_state::SaveState;
use serial::Serial;
use timer::Timer;

use crate::cartridge::CartridgeHeader;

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
  pub pc: u16,
  /// Stack pointer.
  pub sp: u16,
  /// Accumulator.
  pub a: u8,
  /// Flags (`Z N H C` in bits 7-4).
  pub f: u8,
  /// Register B.
  pub b: u8,
  /// Register C.
  pub c: u8,
  /// Register D.
  pub d: u8,
  /// Register E.
  pub e: u8,
  /// Register H.
  pub h: u8,
  /// Register L.
  pub l: u8,
  /// Interrupt master enable.
  pub ime: bool,
  /// CPU halted.
  pub halt: bool,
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
  /// Intended for the `save_state trace` CLI so a stuck or halted CPU can be
  /// watched step by step. Reads the opcode/operands through a short-lived
  /// read-only bus borrow, then executes one instruction via the mutable
  /// bus. Stops early on a HALT stall (no pending interrupt) or a detected
  /// loop rather than printing thousands of repeated lines.
  pub fn trace_instructions(&mut self, count: usize) {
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
        eprintln!(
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

      eprintln!(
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
        eprintln!(
          "  [LOOP: PC={:04X} SP={:04X} seen before]",
          pc_start, sp_end
        );
        break;
      }
      seen.push((pc_start, sp_end));
    }
  }

  pub fn take_serial(&mut self) -> Box<[u8]> {
    let mut out = Vec::new();
    self.drain_serial_into(&mut out);
    out.into()
  }

  /// Append pending serial bytes into a caller-owned buffer, reusing
  /// its capacity across polls. Prefer this over [`Engine::take_serial`]
  /// in steady-state loops (e.g. per-frame polling).
  pub fn drain_serial_into(&mut self, out: &mut Vec<u8>) {
    self.serial.take_output_into(out);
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

  pub fn framebuffer(&self) -> &Framebuffer {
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
