use spelpojk::Engine;
#[test]
fn one() {
  let path = std::env::var("ROM").unwrap();
  let rom: &'static [u8] = Box::leak(std::fs::read(&path).unwrap().into_boxed_slice());
  let mut emu = Engine::try_new(rom).unwrap();
  for _ in 0..400 { emu.tick_cycles(100_000); if emu.debug_magic_breakpoints() > 0 { break; } }
  let r = emu.cpu_regs();
  println!("R A={:02X} B={:02X} C={:02X} D={:02X} E={:02X} H={:02X} L={:02X} pc={:04X}", r.a(), r.b(), r.c(), r.d(), r.e(), r.h(), r.l(), r.pc());
  for _ in 0..10 { emu.tick_cycles(70224); }
  let bytes: Vec<u8> = emu.completed_frame().iter().flat_map(|p| p.to_le_bytes()).collect();
  std::fs::write("/tmp/fb.bin", bytes).unwrap();
}
