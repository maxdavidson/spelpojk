//! Undefined opcodes hang the CPU: nothing after them runs, and no
//! interrupt wakes it (Pan Docs "CPU Instruction Set"; Gambatte
//! hwtests/undef_ops).

mod support;

use spelpojk_core::Engine;

#[test]
fn undefined_opcode_hangs_the_cpu_through_interrupts() {
  let mut rom = vec![0u8; 32 * 1024];
  let code = [
    0x3E, 0x01, // ld a,$01
    0xE0, 0xFF, // ldh (IE),a: VBlank
    0xFB, // ei
    0xD3, // undefined
    0x04, // inc b
    0x18, 0xFD, // jr -3
  ];
  rom[0x100..0x100 + code.len()].copy_from_slice(&code);
  // The VBlank handler would count in C.
  rom[0x40..0x43].copy_from_slice(&[0x0C, 0xD9, 0x00]); // inc c; reti
  support::fix_header_checksum(&mut rom);
  let mut emu = Engine::new(rom).expect("valid ROM");
  let (b, c) = (emu.cpu_regs().b(), emu.cpu_regs().c());
  emu.tick_cycles(3 * 70224);
  let r = emu.cpu_regs();
  assert_eq!(r.pc(), 0x106, "stopped just past the undefined opcode");
  assert_eq!(
    (r.b(), r.c()),
    (b, c),
    "neither the loop nor the handler ran"
  );
}
