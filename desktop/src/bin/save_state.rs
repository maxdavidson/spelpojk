//! Save state management: snapshot and restore full engine state
//! (RAM + registers) for debugging and reproduction.
//!
//! Usage:
//!   # Save current state after running N frames
//!   `save_state` save <rom> <frames> <out-path> [--press=BTN@FROM-TO]...
//!
//!   # Load a save state and dump diagnostic info
//!   `save_state` load <rom> <save-state> [--frames <n>] [--press=BTN@FROM-TO]...
//!
//!   # Load a save state and dump CPU/PPU/IF register state
//!   `save_state` info <save-state>
//!
//!   # Dump IO registers and WRAM from a save state
//!   `save_state` dump <save-state>
//!
//!   # Load a save state, run frames with input, dump PNG screenshots
//!   `save_state` shot <rom> <save-state> <frames> <every> <out-prefix> [--press=BTN@FROM-TO]...

use std::env;

use spelpojk::Button;

use spelpojk_desktop::png::write_png;

/// BGR555 pixel to 24-bit RGB.
fn to_rgb(pixel: u16) -> [u8; 3] {
  let r = (pixel & 0x1F) as u8;
  let g = ((pixel >> 5) & 0x1F) as u8;
  let b = ((pixel >> 10) & 0x1F) as u8;
  let expand = |c: u8| (c << 3) | (c >> 2);
  [expand(r), expand(g), expand(b)]
}

fn button(name: &str) -> Button {
  use Button::{A, B, Down, Left, Right, Select, Start, Up};
  match name {
    "Right" => Right,
    "Left" => Left,
    "Up" => Up,
    "Down" => Down,
    "A" => A,
    "B" => B,
    "Select" => Select,
    "Start" => Start,
    other => panic!("unknown button {other}"),
  }
}

fn dump_info(emulator: &spelpojk::Engine) {
  let regs = emulator.cpu_regs();
  eprintln!("=== Engine State ===");
  eprintln!(
    "PC: {:04X}  SP: {:04X}  A: {:02X}  F: {:02X}",
    regs.pc, regs.sp, regs.a, regs.f
  );
  eprintln!(
    "B: {:02X}  C: {:02X}  D: {:02X}  E: {:02X}",
    regs.b, regs.c, regs.d, regs.e
  );
  eprintln!("H: {:02X}  L: {:02X}", regs.h, regs.l);
  eprintln!("IME: {}  HALT: {}", regs.ime, regs.halt);
  // halt_bug is not exposed in CpuRegs (debug-only field)

  // Dump key IO registers
  // Note: we need to access the memory to read IO registers.
  // For now, just print what we can from cpu_regs.
}

// The subcommand dispatcher is one long `match` by design: each arm owns its
// whole CLI surface, so splitting them across modules would cost more in
// indirection than the line count costs in readability.
#[allow(clippy::too_many_lines)]
fn main() {
  let args: Vec<String> = env::args().collect();

  if args.len() < 2 {
    eprintln!("Usage:");
    eprintln!(
      "  save_state save <rom> <frames> <out-path> [--press=BTN@FROM-TO]..."
    );
    eprintln!(
      "  save_state load <rom> <save-state> [--frames <n>] [--press=BTN@FROM-TO]..."
    );
    eprintln!("  save_state info <save-state>");
    std::process::exit(1);
  }

  match args[1].as_str() {
    "save" => {
      if args.len() < 5 {
        eprintln!(
          "Usage: save_state save <rom> <frames> <out-path> [--press=BTN@FROM-TO]..."
        );
        std::process::exit(1);
      }
      let rom_path = &args[2];
      let frames: u32 = args[3].parse().expect("frames must be a number");
      let out_path = &args[4];

      let mut presses: Vec<(Button, u32, u32)> = Vec::new();
      for arg in args.iter().skip(5) {
        let spec = arg
          .strip_prefix("--press=")
          .expect("want --press=BTN@FROM-TO");
        let (name, range) = spec.split_once('@').expect("want BTN@FROM-TO");
        let (from, to) = range.split_once('-').expect("want FROM-TO");
        presses.push((
          button(name),
          from.parse().expect("FROM must be a number"),
          to.parse().expect("TO must be a number"),
        ));
      }

      let rom = std::fs::read(rom_path).expect("failed to read ROM");
      let mut emu = spelpojk::Engine::new(rom);

      // Load battery save if present
      let sav_path = spelpojk_desktop::platform::sav_path(rom_path);
      if let Ok(data) = std::fs::read(&sav_path) {
        emu.load_battery_bytes(&data);
        eprintln!("loaded {}", sav_path.display());
      }

      let frame_cycles: u64 = 154 * 456;
      for frame in 0..frames {
        for button in [
          Button::Right,
          Button::Left,
          Button::Up,
          Button::Down,
          Button::A,
          Button::B,
          Button::Select,
          Button::Start,
        ] {
          let held = presses
            .iter()
            .any(|(b, from, to)| *b == button && *from <= frame && frame < *to);
          emu.set_button_pressed(button, held);
        }
        emu.tick_cycles(frame_cycles);
      }

      // Save state
      let save = emu.save_state();
      let mut bytes = Vec::new();
      save
        .save_into(&mut bytes)
        .expect("failed to encode save state");
      std::fs::write(out_path, &bytes).expect("failed to write save state");
      eprintln!("saved state to {} ({} bytes)", out_path, bytes.len());
      eprintln!(
        "PC: {:04X}  SP: {:04X}  A: {:02X}  F: {:02X}",
        save.cpu.pc, save.cpu.sp, save.cpu.a, save.cpu.f
      );
      eprintln!(
        "IME: {}  HALT: {}  Line: {}",
        save.cpu.ime, save.cpu.halt, save.ppu.line
      );
    }

    "load" => {
      if args.len() < 4 {
        eprintln!(
          "Usage: save_state load <rom> <save-state> [--frames <n>] [--press=BTN@FROM-TO]..."
        );
        std::process::exit(1);
      }
      let rom_path = &args[2];
      let load_save_path = &args[3];

      let mut load_frames: u32 = 0;
      let mut save_output_path: Option<String> = None;
      let mut presses: Vec<(Button, u32, u32)> = Vec::new();
      let mut i = 4;
      while i < args.len() {
        match args[i].as_str() {
          "--frames" => {
            load_frames =
              args[i + 1].parse().expect("--frames must be a number");
            i += 2;
          }
          "--press" => {
            let spec = &args[i + 1];
            let (name, range) = spec.split_once('@').expect("want BTN@FROM-TO");
            let (from, to) = range.split_once('-').expect("want FROM-TO");
            presses.push((
              button(name),
              from.parse().expect("FROM must be a number"),
              to.parse().expect("TO must be a number"),
            ));
            i += 2;
          }
          "--save" => {
            save_output_path = Some(args[i + 1].clone());
            i += 2;
          }
          _ => {
            eprintln!("Unknown option: {}", args[i]);
            std::process::exit(1);
          }
        }
      }

      let rom = std::fs::read(rom_path).expect("failed to read ROM");
      let mut emu = spelpojk::Engine::new(rom);

      // Load battery save if present
      let sav_path = spelpojk_desktop::platform::sav_path(rom_path);
      if let Ok(data) = std::fs::read(&sav_path) {
        emu.load_battery_bytes(&data);
        eprintln!("loaded {}", sav_path.display());
      }

      // Load save state
      let bytes =
        std::fs::read(load_save_path).expect("failed to read save state");
      let save = spelpojk::SaveState::load_from_bytes(&bytes)
        .expect("failed to load save state");
      emu.load_state(save);
      eprintln!(
        "loaded save state from {} ({} bytes)",
        load_save_path,
        bytes.len()
      );
      dump_info(&emu);

      // Run additional frames if specified
      if load_frames > 0 {
        let frame_cycles: u64 = 154 * 456;
        for frame in 0..load_frames {
          for button in [
            Button::Right,
            Button::Left,
            Button::Up,
            Button::Down,
            Button::A,
            Button::B,
            Button::Select,
            Button::Start,
          ] {
            let held = presses.iter().any(|(b, from, to)| {
              *b == button && *from <= frame && frame < *to
            });
            emu.set_button_pressed(button, held);
          }
          emu.tick_cycles(frame_cycles);
        }
        eprintln!("ran {load_frames} additional frames");
        dump_info(&emu);

        // Save the resulting state if requested
        if let Some(path) = &save_output_path {
          let save = emu.save_state();
          let mut bytes = Vec::new();
          save
            .save_into(&mut bytes)
            .expect("failed to encode save state");
          std::fs::write(path, &bytes).expect("failed to write save state");
          eprintln!(
            "saved resulting state to {} ({} bytes)",
            path,
            bytes.len()
          );
          eprintln!(
            "PC: {:04X}  SP: {:04X}  A: {:02X}  F: {:02X}",
            save.cpu.pc, save.cpu.sp, save.cpu.a, save.cpu.f
          );
          eprintln!(
            "IME: {}  HALT: {}  Line: {}",
            save.cpu.ime, save.cpu.halt, save.ppu.line
          );
        }
      }
    }

    "info" => {
      if args.len() < 3 {
        eprintln!("Usage: save_state info <save-state>");
        std::process::exit(1);
      }
      let save_path = &args[2];
      let bytes = std::fs::read(save_path).expect("failed to read save state");
      let save = spelpojk::SaveState::load_from_bytes(&bytes)
        .expect("failed to load save state");

      eprintln!("=== Save State Info ===");
      eprintln!(
        "CPU: PC={:04X} SP={:04X} A={:02X} F={:02X}",
        save.cpu.pc, save.cpu.sp, save.cpu.a, save.cpu.f
      );
      eprintln!(
        "  B={:02X} C={:02X} D={:02X} E={:02X}",
        save.cpu.b, save.cpu.c, save.cpu.d, save.cpu.e
      );
      eprintln!(
        "  H={:02X} L={:02X} IME={} HALT={} HaltBug={}",
        save.cpu.h, save.cpu.l, save.cpu.ime, save.cpu.halt, save.cpu.halt_bug
      );
      eprintln!(
        "PPU: line={} win_line={} scanline_cycles={}",
        save.ppu.line, save.ppu.win_line, save.ppu.scanline_cycles
      );
      eprintln!("  framebuffer: {} pixels", save.ppu.framebuffer.len());
      eprintln!(
        "Timer: div={} tima={} tma={} tac={}",
        save.timer.div, save.timer.tima, save.timer.tma, save.timer.tac
      );
      eprintln!(
        "  div_cycles={} tima_cycles={}",
        save.timer.div_cycles, save.timer.tima_cycles
      );
      eprintln!(
        "APU: power={} cgb={} frame_step={}",
        save.apu.power, save.apu.cgb, save.apu.frame_step
      );
      eprintln!(
        "  t_cycles={} sweep_timer={}",
        save.apu.t_cycles, save.apu.sweep_timer
      );
      eprintln!(
        "Joypad: pressed={:02X} select={:02X} last_output={:02X}",
        save.joypad.pressed, save.joypad.select, save.joypad.last_output
      );
      eprintln!(
        "Memory: vbk={:02X} svbk={:02X} ie={:02X}",
        save.memory.vbk, save.memory.svbk, save.memory.ie
      );
      eprintln!("  vram: 2 banks x 8192 bytes");
      eprintln!("  wram: 8 banks x 4096 bytes");
      eprintln!("  oam: {} bytes", save.memory.oam.len());
      eprintln!("  io: {} bytes", save.memory.io.len());
      eprintln!("  hram: {} bytes", save.memory.hram.len());
      eprintln!(
        "  hdma src={:04X} dst={:04X} active={} terminated={} hblank_pending={}",
        save.memory.hdma.src,
        save.memory.hdma.dst,
        save.memory.hdma.active,
        save.memory.hdma.terminated,
        save.memory.hdma.hblank_pending
      );
      eprintln!("Cartridge: ram {} bytes", save.cartridge.ram.len());
      eprintln!(
        "Mode: {}",
        if save.mode == spelpojk::SystemMode::Dmg {
          "DMG"
        } else {
          "CGB"
        }
      );
    }

    "dump" => {
      if args.len() < 3 {
        eprintln!("Usage: save_state dump <save-state>");
        std::process::exit(1);
      }
      let save_path = &args[2];
      let bytes = std::fs::read(save_path).expect("failed to read save state");
      let save = spelpojk::SaveState::load_from_bytes(&bytes)
        .expect("failed to load save state");

      // Dump IO registers (0xFF00-0xFF7F)
      eprintln!("=== IO Registers (0xFF00-0xFF7F) ===");
      for i in 0..0x80u16 {
        let val = save.memory.io[i as usize];
        if val != 0 {
          eprintln!("  ${:04X}: {:02X}", 0xFF00 + i, val);
        }
      }

      // Dump key registers
      eprintln!("\n=== Key Registers ===");
      eprintln!("IF (0xFF0F): {:02X}", save.memory.io[0x0F]);
      eprintln!("IE (0xFFFF): {:02X}", save.memory.ie);
      eprintln!("LCDC (0xFF40): {:02X}", save.memory.io[0x40]);
      eprintln!("STAT (0xFF41): {:02X}", save.memory.io[0x41]);
      eprintln!("LY (0xFF44): {:02X}", save.memory.io[0x44]);
      eprintln!("LYC (0xFF45): {:02X}", save.memory.io[0x45]);
      eprintln!("DMA (0xFF46): {:02X}", save.memory.io[0x46]);
      eprintln!("BGP (0xFF47): {:02X}", save.memory.io[0x47]);
      eprintln!("OBP0 (0xFF48): {:02X}", save.memory.io[0x48]);
      eprintln!("OBP1 (0xFF49): {:02X}", save.memory.io[0x49]);
      eprintln!("WX (0xFF4A): {:02X}", save.memory.io[0x4A]);
      eprintln!("WY (0xFF4B): {:02X}", save.memory.io[0x4B]);

      // Dump WRAM bank 0 (0xC000-0xCFFF)
      eprintln!("\n=== WRAM Bank 0 (0xC000-0xCFFF) ===");
      for i in 0..0x1000usize {
        let val = save.memory.wram[i];
        if val != 0 {
          eprintln!("  ${:04X}: {:02X}", 0xC000 + i, val);
        }
      }

      // Dump HRAM (0xFF80-0xFFFE)
      eprintln!("\n=== HRAM (0xFF80-0xFFFE) ===");
      for i in 0..0x7Fu16 {
        let val = save.memory.hram[i as usize];
        if val != 0 {
          eprintln!("  ${:04X}: {:02X}", 0xFF80 + i, val);
        }
      }
    }

    "trace" => {
      if args.len() < 3 {
        eprintln!("Usage: save_state trace <save-state> [--max-instr <n>]");
        std::process::exit(1);
      }
      let save_path = &args[2];
      let bytes = std::fs::read(save_path).expect("failed to read save state");
      let save = spelpojk::SaveState::load_from_bytes(&bytes)
        .expect("failed to load save state");

      let mut max_instr: usize = 1000;
      let mut i = 3;
      while i < args.len() {
        match args[i].as_str() {
          "--max-instr" => {
            max_instr =
              args[i + 1].parse().expect("--max-instr must be a number");
            i += 2;
          }
          _ => {
            eprintln!("Unknown option: {}", args[i]);
            std::process::exit(1);
          }
        }
      }

      // Load into the emulator and trace individual instructions. The ROM is
      // needed so each PC can be decoded to a mnemonic.
      let rom = std::fs::read("/private/tmp/pokecrystal/pokecrystal.gbc")
        .expect("failed to read ROM");
      let mut emu = spelpojk::Engine::new(rom);
      // load_state consumes the snapshot, so read out what the header below
      // prints before handing it over.
      let (trace_pc, trace_sp, trace_ime, trace_halt) =
        (save.cpu.pc, save.cpu.sp, save.cpu.ime, save.cpu.halt);
      let (flags, enabled, control, status, y) = (
        save.memory.io[0x0F],
        save.memory.ie,
        save.memory.io[0x40],
        save.memory.io[0x41],
        save.memory.io[0x44],
      );
      emu.load_state(save);

      eprintln!(
        "=== Trace from {trace_pc:04X} SP={trace_sp:04X} (max {max_instr} instr) ==="
      );
      eprintln!(
        "IME={trace_ime} HALT={trace_halt} IF={flags:02X} IE={enabled:02X} LCDC={control:02X} STAT={status:02X} LY={y:02X}"
      );
      eprintln!(
        "{:<4} {:<22} {:>6}  {}",
        "PC", "INSTR", "CYC", "A F | BC DE HL SP | IME HALT | IF IE  notes"
      );
      emu.trace_instructions(max_instr);
    }

    "shot" => {
      if args.len() < 7 {
        eprintln!(
          "Usage: save_state shot <rom> <save-state> <frames> <every> <out-prefix> [--press=BTN@FROM-TO]..."
        );
        std::process::exit(1);
      }
      let rom_path = &args[2];
      let save_path = &args[3];
      let frames: u32 = args[4].parse().expect("frames must be a number");
      let every: u32 = args[5].parse().expect("every must be a number");
      let out_prefix = &args[6];

      let mut presses: Vec<(Button, u32, u32)> = Vec::new();
      for arg in args.iter().skip(7) {
        let spec = arg
          .strip_prefix("--press=")
          .expect("want --press=BTN@FROM-TO");
        let (name, range) = spec.split_once('@').expect("want BTN@FROM-TO");
        let (from, to) = range.split_once('-').expect("want FROM-TO");
        presses.push((
          button(name),
          from.parse().expect("FROM must be a number"),
          to.parse().expect("TO must be a number"),
        ));
      }

      let rom = std::fs::read(rom_path).expect("failed to read ROM");
      let mut emu = spelpojk::Engine::new(rom);
      let bytes = std::fs::read(save_path).expect("failed to read save state");
      let save = spelpojk::SaveState::load_from_bytes(&bytes)
        .expect("failed to load save state");
      emu.load_state(save);

      for frame in 0..frames {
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
          let held = presses
            .iter()
            .any(|(pb, from, to)| *pb == b && *from <= frame && frame < *to);
          emu.set_button_pressed(b, held);
        }
        emu.tick_cycles(154 * 456);
        if frame % every == 0 {
          let fb = emu.framebuffer();
          let mut rgb = Vec::with_capacity(fb.pixels.len() * 3);
          for &pixel in &fb.pixels {
            rgb.extend_from_slice(&to_rgb(pixel));
          }
          let path = format!("{out_prefix}-{frame:04}.png");
          if frame == 0
            && let Some(parent) = std::path::Path::new(&path).parent()
          {
            std::fs::create_dir_all(parent).expect("failed to create out dir");
          }
          write_png(&path, 160, 144, &rgb).expect("failed to write PNG");
          eprintln!("wrote {path}");
        }
      }
      dump_info(&emu);
    }

    other => {
      eprintln!("Unknown command: {other}");
      eprintln!("Usage:");
      eprintln!(
        "  save_state save <rom> <frames> <out-path> [--press=BTN@FROM-TO]..."
      );
      eprintln!(
        "  save_state load <rom> <save-state> [--frames <n>] [--press=BTN@FROM-TO]..."
      );
      eprintln!("  save_state info <save-state>");
      std::process::exit(1);
    }
  }
}
