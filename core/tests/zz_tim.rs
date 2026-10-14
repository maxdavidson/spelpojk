use spelpojk::Engine;
#[test]
fn tim() {
  let rom: &'static [u8] = Box::leak(std::fs::read("/tmp/mts/mts-20240926-1737-443f6e1/acceptance/timer/rapid_toggle.gb").unwrap().into_boxed_slice());
  let mut emu = Engine::try_new(rom).unwrap();
  let mut started = false; let mut last_tima = 0; let mut cyc: u64 = 0;
  for _ in 0..3_000_000 {
    let r = emu.cpu_regs();
    let pc = r.pc();
    if !started && emu.read(pc) == 0xE0 && emu.read(pc+1) == 0x04 { started = true; cyc = 0; println!("T DIV write at pc={pc:04X}"); }
    let t = emu.tick_cycles(1); cyc += t;
    if started {
      let tima = emu.read(0xFF05);
      if tima != last_tima { let r = emu.cpu_regs(); println!("T cyc={cyc} pc={:04X} TIMA {last_tima:02X}->{tima:02X} BC={:02X}{:02X} DIV={:02X}", r.pc(), r.b(), r.c(), emu.read(0xFF04)); last_tima = tima; }
      if emu.cpu_regs().pc() == 0x50 { println!("T intr cyc={cyc} BC={:02X}{:02X}", emu.cpu_regs().b(), emu.cpu_regs().c()); return; }
    }
  }
}
