use spelpojk::Engine;
#[test]
fn spr() {
  let rom: &'static [u8] = include_bytes!("roms/mooneye/acceptance/ppu/intr_2_mode0_timing_sprites.gb");
  let mut emu = Engine::try_new(rom).unwrap();
  for _ in 0..400 { emu.tick_cycles(100_000); if emu.debug_magic_breakpoints() > 0 { break; } }
  for _ in 0..10 { emu.tick_cycles(70224); }
  let fb = emu.completed_frame();
  let bytes: Vec<u8> = fb.iter().flat_map(|p| p.to_le_bytes()).collect();
  std::fs::write("/tmp/fb.bin", bytes).unwrap();
}
