use spelpojk::Engine;
#[test]
fn slo() {
  let rom: &'static [u8] = include_bytes!("roms/mooneye/acceptance/ppu/stat_lyc_onoff.gb");
  let mut emu = Engine::try_new(rom).unwrap();
  let mut prev_pc = 0u16;
  for _ in 0..3_000_000u64 {
    let r = emu.cpu_regs();
    let pc = r.pc();
    let op = emu.read(pc);
    let op1 = emu.read(pc.wrapping_add(1));
    if pc == 0x48 { println!("S STAT intr from {prev_pc:04X}"); }
    let stat_read = op == 0xF0 && op1 == 0x41;
    let lcdc_write = op == 0xE0 && op1 == 0x40;
    emu.tick_cycles(1);
    if stat_read { println!("S {pc:04X} read STAT -> {:02X} (LY={} LYC={})", emu.cpu_regs().a(), emu.read(0xFF44), emu.read(0xFF45)); }
    if lcdc_write { println!("S {pc:04X} LCDC <- {:02X}", emu.read(0xFF40)); }
    prev_pc = pc;
    if emu.debug_magic_breakpoints() > 0 { let r = emu.cpu_regs(); println!("S done B={:02X} pc={:04X}", r.b(), r.pc()); return; }
  }
}
