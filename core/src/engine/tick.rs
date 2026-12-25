use super::*;

/// Run one instruction, ticking the devices as each of its M-cycles completes:
/// the CPU reads and writes the devices in the M-cycle they are at, not at the
/// end of the instruction. Returns the instruction's M-cycles and its
/// master-clock T-cycles. The HDMA drain stays at the instruction end.
#[allow(clippy::too_many_arguments)]
fn run_instruction(
  cpu: &mut CPU,
  joypad: &mut Joypad,
  apu: &mut APU,
  timer: &mut Timer,
  serial: &mut Serial,
  cartridge: &mut Cartridge,
  mem: &mut Memory,
  ppu: &mut PPU,
) -> (u32, u32) {
  let mut m_total = 0;
  let mut t_total = 0;
  // A GDMA or HDMA block holds the CPU while the devices run on (Pan Docs
  // "VRAM DMA": 8 M-cycles a block, 16 in double speed).
  let stall = mem.take_dma_stall();
  for _ in 0..stall {
    // The same M-cycle the CPU's own ticks run, so every device sees the
    // same counter whichever path ran the cycle.
    t_total +=
      Bus::new(joypad, apu, timer, serial, cartridge, mem).tick_devices(ppu);
    m_total += 1;
  }
  if stall > 0 {
    return (m_total, t_total);
  }
  let mut bus = Bus::new(joypad, apu, timer, serial, cartridge, mem);
  cpu.step_with(&mut bus, |bus| {
    t_total += bus.tick_devices(ppu);
    m_total += 1;
  });
  (m_total, t_total)
}

impl Engine {
  /// Advance emulation by at least `cycles_to_run` T-cycles, and return how
  /// many actually ran.
  ///
  /// Whole instructions run, and a VRAM DMA the last one started runs to its
  /// end, so the count can overshoot. No CPU stall is left pending between
  /// calls: a save state has no field for one.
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

    while cycles_advanced < cycles_to_run || mem.dma_stall_pending() {
      let (_, t) =
        run_instruction(cpu, joypad, apu, timer, serial, cartridge, mem, ppu);
      // HDMA HBlank pacing: drain one sixteen-byte block the PPU entered.
      // The engine does it, not the PPU, so the source may be ROM/SRAM
      // (the bus, which the PPU lacks). One block per detected HBlank.
      drain_hdma_block(joypad, apu, timer, serial, cartridge, mem);

      cycles_advanced += u64::from(t);
    }

    cycles_advanced
  }

  /// Trace up to `count` instructions from the current PC, printing each
  /// one with its mnemonic, size in M-cycles, and a register snapshot.
  /// Interrupt dispatches are flagged with a `-> <vector>` annotation, and
  /// an infinite loop (a repeated PC+SP state) is detected and reported.
  ///
  /// Returns the trace as text, one line per instruction, so the caller
  /// decides where it goes: the core writes nothing itself. Intended for
  /// debugging a stuck or halted CPU, watched step by step. Reads the opcode/operands through a short-lived
  /// read-only bus borrow, then executes one instruction via the mutable
  /// bus. Stops early on a HALT stall (no pending interrupt) or a detected
  /// loop rather than printing thousands of repeated lines.
  pub fn trace_instructions(&mut self, count: usize) -> String {
    // The five interrupt vectors ($40/$48/$50/$58/$60). A PC landing here
    // without matching the just-executed instruction's natural fallthrough
    // means an interrupt was serviced.
    const VECTORS: [u16; 5] = [0x0040, 0x0048, 0x0050, 0x0058, 0x0060];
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

    let mut out = String::new();

    // Track (PC, SP) states to detect infinite loops.
    let mut seen: Vec<[u16; 6]> = Vec::new();

    for _ in 0..count {
      // A pending DMA stall runs no instruction: burn it first so the line
      // below is the instruction that follows.
      if mem.dma_stall_pending() {
        run_instruction(cpu, joypad, apu, timer, serial, cartridge, mem, ppu);
      }
      let pc_start = cpu.regs().pc();

      // Decode the instruction we are about to run so we can label it.
      // Read the opcode and operands through a read-only bus borrow, then
      // drop it before the mutable tick below.
      let op =
        Bus::new(joypad, apu, timer, serial, cartridge, mem).read(pc_start);
      let o1 = Bus::new(joypad, apu, timer, serial, cartridge, mem)
        .read(pc_start.wrapping_add(1));
      let o2 = Bus::new(joypad, apu, timer, serial, cartridge, mem)
        .read(pc_start.wrapping_add(2));
      let instr = crate::instr::Instruction::decode(op, [o1, o2]);

      let iflag =
        Bus::new(joypad, apu, timer, serial, cartridge, mem).read(0xFF0F);
      let ie =
        Bus::new(joypad, apu, timer, serial, cartridge, mem).read(0xFFFF);
      let pending = iflag & ie & 0x1F;

      // HALT stall: with no pending interrupt the CPU burns one M-cycle per
      // tick without moving PC -- an infinite hang. Report and stop rather
      // than printing the same line forever.
      if cpu.regs().halt() && pending == 0 {
        let _ = writeln!(
          out,
          "{pc_start:04X}: HALT (stalled, no pending interrupt) IF={iflag:02X} IE={ie:02X}"
        );
        break;
      }

      let ime_before = cpu.regs().ime();
      let (m, _) =
        run_instruction(cpu, joypad, apu, timer, serial, cartridge, mem, ppu);

      let after = cpu.regs();
      let pc_end = after.pc();
      let sp_end = after.sp();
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
        m,
        after.a(),
        after.f(),
        (u16::from(after.b()) << 8) | u16::from(after.c()),
        (u16::from(after.d()) << 8) | u16::from(after.e()),
        (u16::from(after.h()) << 8) | u16::from(after.l()),
        sp_end,
        after.ime(),
        after.halt(),
        iflag,
        ie,
        if interrupted {
          format!("   <-- INT -> {pc_end:04X}")
        } else {
          String::new()
        },
      );

      // Loop detection: a repeated PC, SP and register state means we are stuck.
      let r = after;
      let state = [
        pc_start,
        sp_end,
        (u16::from(r.a()) << 8) | u16::from(r.f()),
        (u16::from(r.b()) << 8) | u16::from(r.c()),
        (u16::from(r.d()) << 8) | u16::from(r.e()),
        (u16::from(r.h()) << 8) | u16::from(r.l()),
      ];
      if seen.contains(&state) {
        let _ = writeln!(
          out,
          "  [LOOP: PC={pc_start:04X} SP={sp_end:04X} seen before]"
        );
        break;
      }
      seen.push(state);
    }
    // Finish a DMA stall the last instruction left, as `tick_cycles` does.
    self.tick_cycles(0);
    out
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
  /// would never return. With the LCD off the CPU and the other devices keep
  /// running for the full budget, and the frame counter does not advance.
  ///
  /// As in [`Engine::tick_cycles`], a VRAM DMA under way at the end runs to
  /// its end first. That is much shorter than a frame, so the frame that was
  /// waited for is still the completed one.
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
    while mem.dma_stall_pending()
      || (run < max_cycles && ppu.vblanks() != target)
    {
      let (_, t) =
        run_instruction(cpu, joypad, apu, timer, serial, cartridge, mem, ppu);
      // Every CPU step costs at least one M-cycle, so `run` always grows and
      // the `max_cycles` bound terminates the loop, LCD on or off.
      debug_assert!(t > 0, "a CPU step must advance time");

      drain_hdma_block(joypad, apu, timer, serial, cartridge, mem);

      run += u64::from(t);
    }
    run
  }
}

/// Copy one `HBlank` DMA block when the PPU has entered `HBlank`. The copy runs
/// through the bus so the source may be ROM or SRAM, which `Memory` alone
/// cannot reach. Advancing by one block per drain lets a multi-block run copy
/// contiguous regions rather than overwriting the same sixteen bytes. Overflow
/// past VRAM stops the transfer early (Pan Docs).
fn drain_hdma_block(
  joypad: &mut Joypad,
  apu: &mut APU,
  timer: &mut Timer,
  serial: &mut Serial,
  cartridge: &mut Cartridge,
  mem: &mut Memory,
) {
  if !mem.hdma_hblank_pending() {
    return;
  }
  mem.clear_hdma_hblank_pending();
  let (src, dst) = mem.hdma_block();
  if dst.wrapping_add(16) > 0xA000 {
    mem.finish_gdma(0);
    return;
  }
  for j in 0..16u16 {
    let byte = Bus::new(joypad, apu, timer, serial, cartridge, mem)
      .read(src.wrapping_add(j));
    mem.write(dst.wrapping_add(j), byte);
  }
  mem.add_dma_stall(1);
  mem.advance_hdma_block();
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::test_support::fix_header_checksum;
  use crate::time::TCycles;

  /// A CGB ROM with a valid header, so the timer's counter starts at zero.
  fn rom() -> Vec<u8> {
    let mut rom = vec![0u8; 32 * 1024];
    rom[0x0143] = 0xC0; // CGB required
    rom[0x0147] = 0x00; // Mapper None
    rom[0x0148] = 0x00; // 32 KiB
    rom[0x0149] = 0x00; // no cartridge RAM
    fix_header_checksum(&mut rom);
    rom
  }

  /// SB after two M-cycles, with the timer counter at `counter` and an
  /// internal clock transfer under way. The two M-cycles are either a DMA
  /// stall (no blocks: the two M-cycles of start and stop) or two NOPs, which
  /// is what the ROM's zeroes decode to.
  fn sb_after_two_m_cycles(counter: u16, stall: bool) -> u8 {
    let mut emu =
      Engine::new_in_mode(rom(), SystemMode::Cgb).expect("valid ROM");
    emu.timer.tick(TCycles(u32::from(counter)), &mut emu.mem);
    emu.serial.write(0xFF02, 0x81, &mut emu.mem);
    if stall {
      emu.mem.add_dma_stall(0);
    }
    emu.tick_cycles(8);
    emu.serial.read(0xFF01)
  }

  /// The stall path and the CPU path must hand serial the same counter. Serial
  /// shifts on the counter's bit 8 edges, so a counter read one M-cycle late
  /// disagrees at some alignments: every alignment is checked here, and the
  /// CPU path must shift at some of them, or the check proves nothing.
  #[test]
  fn stall_and_cpu_m_cycles_clock_serial_from_the_same_counter() {
    assert!(
      (0..512).any(|counter| sb_after_two_m_cycles(counter, false) != 0),
      "the CPU path never shifts serial"
    );
    for counter in 0..512 {
      assert_eq!(
        sb_after_two_m_cycles(counter, true),
        sb_after_two_m_cycles(counter, false),
        "serial disagrees at counter {counter}"
      );
    }
  }
}
