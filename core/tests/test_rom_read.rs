#[test]
fn test_rom_read() {
  static ROM: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/roms/blargg/cpu_instrs_individual/02-interrupts.gb"
  ));
  let mut emu = spelpojk_core::Engine::new(ROM.to_vec()).expect("valid ROM");
  let b0 = emu.read(0x0000);
  let b1 = emu.read(0x4000);
  let b2 = emu.read(0x4001);
  eprintln!("read(0x0000) = {b0:#04x}");
  eprintln!("read(0x4000) = {b1:#04x}");
  eprintln!("read(0x4001) = {b2:#04x}");
  assert_eq!(b1, 0xC3, "Expected 0xC3 at 0x4000");
}
