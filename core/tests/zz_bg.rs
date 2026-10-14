use spelpojk::Engine;
#[test]
fn bg() {
  let rom: &'static [u8] = Box::leak(std::fs::read(std::env::var("ROM").unwrap()).unwrap().into_boxed_slice());
  let mut emu = Engine::try_new(rom).unwrap();
  emu.tick_cycles(100_000 * 300);
  for row in 0..32u16 { let line: Vec<String> = (0..20u16).map(|c| format!("{:02X}", emu.read(0x9800 + row * 32 + c))).collect(); println!("B {row:2} {}", line.join(" ")); }
}
