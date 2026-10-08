//! Temp: does tick_cycles(154*456) land exactly on a frame boundary?
const FRAME_CYCLES: u64 = 154 * 456;

fn main() {
  for rom in ["roms-local/Tetris.gb", "roms-local/PokemonCrystal.gbc"] {
    let data = std::fs::read(rom).unwrap();
    let mut emu = spelpojk::Engine::new(data);
    emu.tick_cycles(FRAME_CYCLES);
    // LY must read 0 at a frame boundary. Anything else means lines of
    // the next frame are already in the framebuffer.
    let mut lys = Vec::new();
    let mut overshoot = 0;
    for _ in 0..60 {
      let n = emu.tick_cycles(FRAME_CYCLES);
      lys.push(emu.read(0xFF44));
      if n != FRAME_CYCLES {
        overshoot += 1;
      }
    }
    let nonzero = lys.iter().filter(|&&l| l != 0).count();
    println!("{rom}:");
    println!("   LY after each tick_frame (first 20): {:?}", &lys[..20]);
    println!("   frames landing off-boundary: {nonzero}/60, overshoot calls: {overshoot}/60");
  }
}
