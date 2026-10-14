use spelpojk::Engine;
use std::collections::VecDeque;
#[test]
fn src() {
  let rom: &'static [u8] = Box::leak(std::fs::read("/tmp/mts/mts-20240926-1737-443f6e1/acceptance/oam_dma/sources-GS.gb").unwrap().into_boxed_slice());
  let mut emu = Engine::try_new(rom).unwrap();
  let mut ring: VecDeque<String> = VecDeque::new();
  for _ in 0..5_000_000 {
    let r = emu.cpu_regs();
    ring.push_back(format!("pc={:04X} op={:02X} sp={:04X} a={:02X} hl={:02X}{:02X}", r.pc(), emu.read(r.pc()), r.sp(), r.a(), r.h(), r.l()));
    if ring.len() > 30 { ring.pop_front(); }
    emu.tick_cycles(1);
    let pc = emu.cpu_regs().pc();
    if pc < 0x100 && pc != 0x0000 { for l in &ring { println!("S {l}"); } println!("S -> {pc:04X}"); return; }
  }
}
