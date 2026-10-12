use super::*;

impl Engine {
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
      let cycles =
        cpu.tick(&mut Bus::new(joypad, apu, timer, serial, cartridge, mem));
      // Double speed halves the T-cycles an M-cycle occupies, so the
      // master-clock subsystems see less time per instruction while
      // the CPU executes twice as many. The timer hangs off the CPU
      // clock, so it takes the scaled count.
      let speed = mem.speed();
      let t = cycles.as_t(speed);

      apu.tick(t);
      timer.tick(t.cpu_scaled(speed), mem);
      serial.tick(t.cpu_scaled(speed), mem);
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
            let byte = Bus::new(joypad, apu, timer, serial, cartridge, mem)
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
          "{:>4}: HALT (stalled, no pending interrupt) IF={:02X} IE={:02X}",
          pc_start, iflag, ie
        );
        break;
      }

      let ime_before = cpu.regs().ime();
      let cycles =
        cpu.tick(&mut Bus::new(joypad, apu, timer, serial, cartridge, mem));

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
        cycles.0,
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
      // Same one-instruction clock as `tick_cycles`, inlined so the borrow
      // split above still holds.
      let cycles =
        cpu.tick(&mut Bus::new(joypad, apu, timer, serial, cartridge, mem));
      let speed = mem.speed();
      let t = cycles.as_t(speed);
      // Every CPU step costs at least one M-cycle, so `run` always grows and
      // the `max_cycles` bound terminates the loop, LCD on or off.
      debug_assert!(t.0 > 0, "a CPU step must advance time");

      apu.tick(t);
      timer.tick(t.cpu_scaled(speed), mem);
      serial.tick(t.cpu_scaled(speed), mem);
      ppu.tick(t, mem);

      if mem.hdma_hblank_pending() {
        mem.clear_hdma_hblank_pending();
        let (src, dst) = mem.hdma_block();
        if dst.wrapping_add(16) > 0xA000 {
          mem.finish_gdma();
        } else {
          for j in 0..16u16 {
            let byte = Bus::new(joypad, apu, timer, serial, cartridge, mem)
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
}
