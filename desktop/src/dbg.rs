//! Shared debugger state between the emulation thread (pixels video)
//! and the TUI thread (terminal text).
//!
//! The emu thread owns `Engine` and publishes a [`DebugSnapshot`] per
//! loop iteration; the TUI renders from it at its own pace, so terminal
//! redraws can never stall emulation. Control flows the other way via
//! [`Control`] (pause/step/screenshot/quit). All locks are held for
//! microseconds; poisoning is treated as fatal like elsewhere.

use spelpojk::instr::Instruction;
use spelpojk::{CpuRegs, Engine, MapperState};
use std::sync::Mutex;

/// PPU/video registers of interest, sampled between frames.
#[derive(Clone, Copy, Debug, Default)]
pub struct PpuRegs {
  /// LCDC / STAT / LY / LYC.
  pub lcdc: u8,
  /// LCDC / STAT / LY / LYC.
  pub stat: u8,
  /// LCDC / STAT / LY / LYC.
  pub ly: u8,
  /// LCDC / STAT / LY / LYC.
  pub lyc: u8,
  /// SCY / SCX / WY / WX.
  pub scy: u8,
  /// SCY / SCX / WY / WX.
  pub scx: u8,
  /// SCY / SCX / WY / WX.
  pub wy: u8,
  /// SCY / SCX / WY / WX.
  pub wx: u8,
  /// VBK / BGP / OBP0 / OBP1.
  pub vbk: u8,
  /// VBK / BGP / OBP0 / OBP1.
  pub bgp: u8,
  /// VBK / BGP / OBP0 / OBP1.
  pub obp0: u8,
  /// VBK / BGP / OBP0 / OBP1.
  pub obp1: u8,
  /// IE / IF.
  pub ie: u8,
  /// IE / IF.
  pub iff: u8,
}

/// One publish unit: everything the TUI renders. Plain data, no
/// borrow of the engine, so the TUI thread owns it outright.
#[derive(Clone, Debug, Default)]
pub struct DebugSnapshot {
  /// Emulated frames since boot.
  pub frame: u64,
  /// Measured emulation rate (frames/sec, per-second counter).
  pub fps: f32,
  /// CPU registers (`None` before the first publish).
  pub regs: Option<CpuRegs>,
  /// Disassembly at PC (bank-correct bus reads).
  /// Disassembly at PC (bank-correct bus reads). Sized generously;
  /// the TUI shows as many lines as fit its height.
  pub disasm: Vec<String>,
  /// Last distinct PCs, newest first: tells an idle loop (HALT/delay,
  /// where games spend most frames) apart from a stuck CPU.
  pub pc_trace: [u16; 8],
  /// APU mixer/global regs and per-channel NR blocks (bus reads).
  pub apu_nr50: u8,
  /// APU mixer/global regs and per-channel NR blocks (bus reads).
  pub apu_nr51: u8,
  /// APU mixer/global regs and per-channel NR blocks (bus reads).
  pub apu_nr52: u8,
  /// Four channels x five NR slots (CH2/CH4 have four; last stays 0).
  pub apu_ch: [[u8; 5]; 4],
  /// Wave RAM ($FF30-$FF3F).
  pub apu_wave: [u8; 16],
  /// Cartridge header metadata (static per ROM).
  pub cart_title: String,
  /// Cartridge header metadata (static per ROM).
  pub cart_mapper: String,
  /// Feature bits (RAM=1 BATTERY=2 RTC=4 RUMBLE=8 MOTION=16).
  pub cart_feat: u8,
  /// ROM/RAM bank counts and battery presence.
  pub cart_rom_banks: usize,
  /// ROM/RAM bank counts and battery presence.
  pub cart_ram_banks: usize,
  /// ROM/RAM bank counts and battery presence.
  pub cart_battery: bool,
  /// Live mapper bank selection.
  pub mapper: MapperState,
  /// DIV/TIMA/TMA/TAC, SVBK, CGB mode.
  pub timer: [u8; 4],
  /// DIV/TIMA/TMA/TAC, SVBK, CGB mode.
  pub svbk: u8,
  /// DIV/TIMA/TMA/TAC, SVBK, CGB mode.
  pub cgb: bool,
  /// PPU and interrupt registers.
  pub ppu: PpuRegs,
  /// BG / OBJ palettes as BGR555 words.
  pub bg_pal: [[u16; 4]; 8],
  /// BG / OBJ palettes as BGR555 words.
  pub obj_pal: [[u16; 4]; 8],
  /// SP at sample time, plus 32 bytes of stack.
  pub sp: u16,
  /// SP at sample time, plus 32 bytes of stack.
  pub stack: [u8; 32],
}

/// Debugger controls (TUI writes, emu reads).
#[derive(Clone, Debug, Default)]
pub struct Control {
  /// Emulation halted (registers still publish).
  pub paused: bool,
  /// Single frames to advance, then re-pause.
  pub step_frames: u32,
  /// Single instructions to advance, then re-pause.
  pub step_instrs: u32,
  /// TUI asked the emu thread to dump a screenshot.
  pub screenshot: bool,
  /// Turbo: uncapped emulation plus no-vsync present (fast as possible).
  pub turbo: bool,
  /// Either side wants out; both threads break their loops.
  pub quit: bool,
}

/// The two channels between threads.
pub struct Shared {
  /// Latest snapshot (emu writes, TUI reads).
  pub snap: Mutex<DebugSnapshot>,
  /// Controls (TUI writes, emu reads).
  pub ctl: Mutex<Control>,
  /// One-line feedback for the status bar (emu writes).
  pub msg: Mutex<String>,
}

impl Shared {
  pub fn new() -> Self {
    Self {
      snap: Mutex::new(DebugSnapshot::default()),
      ctl: Mutex::new(Control::default()),
      msg: Mutex::new(String::new()),
    }
  }
}

impl Default for Shared {
  fn default() -> Self {
    Self::new()
  }
}

/// Read one CGB palette bank through index/data regs, restoring the
/// index afterwards so game transfers in flight see no disturbance.
/// Only meaningful on CGB: DMG has no palette RAM, and those registers
/// read back `$FF` there.
fn read_palettes(
  emu: &mut Engine,
  idx_reg: u16,
  data_reg: u16,
) -> [[u16; 4]; 8] {
  let saved = emu.read(idx_reg);
  let mut out = [[0u16; 4]; 8];
  for pal in 0..8u16 {
    for color in 0..4u16 {
      // Aim the index per byte: the core only auto-increments it on
      // writes, so a plain read loop would sample one entry 64 times.
      let mut byte = |i: u16| {
        emu.write(idx_reg, 0x80 | i as u8);
        emu.read(data_reg)
      };
      let lo = byte(pal * 8 + color * 2);
      let hi = byte(pal * 8 + color * 2 + 1);
      out[pal as usize][color as usize] = u16::from_le_bytes([lo, hi]);
    }
  }
  emu.write(idx_reg, saved);
  out
}

/// Decoded instructions per snapshot: covers tall terminals with
/// headroom (the TUI takes what fits its height).
pub const MAX_DISASM: usize = 48;

/// Fill a snapshot from the live engine. Only bus reads plus the
/// register snapshot: no writes except the palette-index save/restore.
pub fn snapshot(
  emu: &mut Engine,
  frame: u64,
  pc_trace: [u16; 8],
) -> DebugSnapshot {
  let regs = emu.cpu_regs();
  let mut pc = regs.pc;
  let mut disasm = Vec::with_capacity(MAX_DISASM);
  for _ in 0..MAX_DISASM {
    let op = emu.read(pc);
    let o1 = emu.read(pc.wrapping_add(1));
    let o2 = emu.read(pc.wrapping_add(2));
    let instr = Instruction::decode(op, [o1, o2]);
    // Only the bytes this instruction actually occupies.
    let bytes = match instr.size() {
      1 => format!("{op:02X}"),
      2 => format!("{op:02X} {o1:02X}"),
      _ => format!("{op:02X} {o1:02X} {o2:02X}"),
    };
    disasm.push(format!("#{pc:04X} {bytes:<8}  {instr}"));
    pc = pc.wrapping_add(u16::from(instr.size()));
  }
  let mut stack = [0u8; 32];
  for (i, b) in stack.iter_mut().enumerate() {
    *b = emu.read(regs.sp.wrapping_add(i as u16));
  }
  // Palette RAM only exists on CGB: DMG's index/data registers read
  // back $FF, and its shades come from the pan registers the view
  // already prints.
  let cgb = emu.mode() == spelpojk::SystemMode::Cgb;
  // APU channel blocks: NR10/NR16/NR1A/NR20 bases, five slots each
  // (CH2/CH4 have four live registers; the fifth stays 0).
  let mut apu_ch = [[0u8; 5]; 4];
  for (ch, base) in [0xFF10u16, 0xFF16, 0xFF1A, 0xFF20].iter().enumerate() {
    let n = if ch % 2 == 0 { 5 } else { 4 };
    for i in 0..n {
      apu_ch[ch][i] = emu.read(base + i as u16);
    }
  }
  let mut apu_wave = [0u8; 16];
  for (i, b) in apu_wave.iter_mut().enumerate() {
    *b = emu.read(0xFF30 + i as u16);
  }
  let header = emu.header();
  // Owned copies up front: the header borrows the engine while later
  // reads need it mutably.
  let cart_title = header.title().unwrap_or("<?>").to_string();
  let cart_mapper = header
    .mapper_type()
    .map(|m| format!("{m:?}"))
    .unwrap_or_else(|_| "<?>".to_string());
  let cart_feat = header.features().map(|f| f.bits()).unwrap_or(0);
  let cart_rom_banks = header.rom_banks().unwrap_or(0);
  let cart_ram_banks = header.ram_banks().unwrap_or(0);
  let cart_battery = cart_feat & 0x02 != 0;
  drop(header);
  DebugSnapshot {
    frame,
    fps: 0.0,
    pc_trace,
    regs: Some(regs),
    disasm,
    ppu: PpuRegs {
      lcdc: emu.read(0xFF40),
      stat: emu.read(0xFF41),
      ly: emu.read(0xFF44),
      lyc: emu.read(0xFF45),
      scy: emu.read(0xFF42),
      scx: emu.read(0xFF43),
      wy: emu.read(0xFF4A),
      wx: emu.read(0xFF4B),
      vbk: emu.read(0xFF4F),
      bgp: emu.read(0xFF47),
      obp0: emu.read(0xFF48),
      obp1: emu.read(0xFF49),
      ie: emu.read(0xFFFF),
      iff: emu.read(0xFF0F),
    },
    bg_pal: if cgb {
      read_palettes(emu, 0xFF68, 0xFF69)
    } else {
      [[0u16; 4]; 8]
    },
    obj_pal: if cgb {
      read_palettes(emu, 0xFF6A, 0xFF6B)
    } else {
      [[0u16; 4]; 8]
    },
    sp: regs.sp,
    stack,
    apu_nr50: emu.read(0xFF24),
    apu_nr51: emu.read(0xFF25),
    apu_nr52: emu.read(0xFF26),
    apu_ch,
    apu_wave,
    cart_title,
    cart_mapper,
    cart_feat,
    cart_rom_banks,
    cart_ram_banks,
    cart_battery,
    mapper: emu.debug_mapper(),
    timer: [
      emu.read(0xFF04),
      emu.read(0xFF05),
      emu.read(0xFF06),
      emu.read(0xFF07),
    ],
    svbk: emu.read(0xFF70),
    cgb: emu.mode() == spelpojk::SystemMode::Cgb,
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  /// Minimal bootable CGB ROM image (header + checksum only).
  fn test_rom() -> Vec<u8> {
    let mut rom = vec![0u8; 64 * 1024];
    rom[0x0143] = 0x80; // CGB supported (palette regs live)
    rom[0x0147] = 0x00;
    rom[0x0148] = 0x01;
    rom[0x0149] = 0x00;
    let mut checksum: u8 = 0;
    for &b in &rom[0x0134..=0x014C] {
      checksum = checksum.wrapping_sub(b).wrapping_sub(1);
    }
    rom[0x014D] = checksum;
    rom
  }

  /// Snapshot builder runs against a live engine and borrows nothing.
  #[test]
  fn snapshot_publishes_without_borrowing() {
    let mut emu = Engine::new(test_rom());
    emu.tick_cycles(1000);
    let snap = snapshot(&mut emu, 7, [0u16; 8]);
    assert_eq!(snap.frame, 7);
    let regs = snap.regs.expect("regs publish");
    assert_eq!(regs.pc, emu.cpu_regs().pc);
    assert_eq!(snap.sp, regs.sp);
    assert_eq!(snap.disasm.len(), MAX_DISASM);
    assert!(!snap.disasm[0].is_empty());
    // Palette index regs survive the dump untouched.
    assert_eq!(emu.read(0xFF68) & 0xBF, 0);
  }

  /// Recompute a header checksum after a byte change.
  fn reseal(rom: &mut [u8]) {
    let mut checksum: u8 = 0;
    for &b in &rom[0x0134..=0x014C] {
      checksum = checksum.wrapping_sub(b).wrapping_sub(1);
    }
    rom[0x014D] = checksum;
  }

  /// CGB palettes come from palette RAM: poke a known entry in each
  /// bank and read it back through the snapshot.
  #[test]
  fn cgb_snapshot_reads_palette_ram() {
    let mut emu = Engine::new(test_rom());
    emu.tick_cycles(1000);
    emu.write(0xFF68, 0x80); // auto-increment from BG palette 0
    emu.write(0xFF69, 0x34);
    emu.write(0xFF69, 0x12);
    emu.write(0xFF6A, 0x80 | (7 * 8 + 3 * 2)); // OBJ palette 7, color 3
    emu.write(0xFF6B, 0xDC);
    emu.write(0xFF6B, 0xFE);

    let snap = snapshot(&mut emu, 0, [0u16; 8]);

    assert!(snap.cgb);
    assert_eq!(snap.bg_pal[0][0], 0x1234);
    assert_eq!(snap.obj_pal[7][3], 0xFEDC);
    // Index restored, so the dump is repeatable.
    assert_eq!(emu.read(0xFF68), 0x82);
  }

  /// DMG has no palette RAM (its index/data regs read back $FF), so the
  /// snapshot must not walk it there; the view derives DMG shades from
  /// the pan registers the snapshot does publish.
  #[test]
  fn dmg_snapshot_leaves_palette_ram_alone() {
    let mut rom = test_rom();
    rom[0x0143] = 0x00; // DMG only
    reseal(&mut rom);
    let mut emu = Engine::new(rom);
    emu.tick_cycles(1000);

    let snap = snapshot(&mut emu, 0, [0u16; 8]);

    assert!(!snap.cgb);
    assert_eq!(snap.bg_pal, [[0u16; 4]; 8]);
    assert_eq!(snap.obj_pal, [[0u16; 4]; 8]);
    // Pan registers still publish, and their regs stay untouched.
    assert_eq!(snap.ppu.bgp, emu.read(0xFF47));
    assert_eq!(emu.read(0xFF69), 0xFF);
  }
}
