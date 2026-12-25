//! `trace_instructions`: counted loops are not infinite loops, and a pending
//! VRAM DMA stall does not show up as an instruction.
mod support;

use spelpojk_core::{Engine, SystemMode};

fn engine(program: &[u8]) -> Engine {
  let mut rom = vec![0u8; 32 * 1024];
  rom[0x0143] = 0x80;
  rom[0x0100..0x0100 + program.len()].copy_from_slice(program);
  support::fix_header_checksum(&mut rom);
  Engine::new_in_mode(rom, SystemMode::Cgb).expect("valid CGB ROM")
}

#[test]
fn a_counted_loop_is_traced_to_the_end() {
  // LD B,3 ; DEC B ; JR NZ,-3 ; NOP...
  let mut emu = engine(&[0x06, 0x03, 0x05, 0x20, 0xFD, 0x00, 0x00]);
  let out = emu.trace_instructions(9);
  assert!(!out.contains("LOOP"), "false loop report:\n{out}");
  assert_eq!(out.lines().count(), 9, "{out}");
}

#[test]
fn a_real_infinite_loop_is_still_reported() {
  // JR -2
  let mut emu = engine(&[0x18, 0xFE]);
  assert!(emu.trace_instructions(10).contains("LOOP"));
}

#[test]
fn a_pending_dma_stall_is_not_traced_as_an_instruction() {
  let mut emu = engine(&[0x00, 0x00, 0x00]);
  emu.write(0xFF51, 0xC0);
  emu.write(0xFF52, 0x00);
  emu.write(0xFF53, 0x80);
  emu.write(0xFF54, 0x00);
  emu.write(0xFF55, 0x00); // GDMA, one block
  let out = emu.trace_instructions(2);
  assert!(!out.contains("LOOP"), "{out}");
  assert!(
    out.lines().next().expect("a line").contains("0100"),
    "{out}"
  );
  assert!(
    out.lines().nth(1).expect("a line").contains("0101"),
    "{out}"
  );
}

#[test]
fn tracing_runs_an_hblank_dma_as_ticking_does() {
  let start = || {
    let mut emu = engine(&[0x00; 3]);
    emu.write(0xFF51, 0x01); // source $0100, the program
    emu.write(0xFF52, 0x00);
    emu.write(0xFF53, 0x88); // destination $8800
    emu.write(0xFF54, 0x00);
    emu.write(0xFF55, 0x83); // HBlank DMA, 4 blocks
    emu
  };
  let mut traced = start();
  traced.trace_instructions(1_000);
  let mut ticked = start();
  while ticked.cpu_regs().pc() != traced.cpu_regs().pc() {
    ticked.tick_cycles(1);
  }
  assert_eq!(ticked.read(0xFF55), 0xFF, "the transfer finished");
  let (mut a, mut b) = (Vec::new(), Vec::new());
  traced.save_state().save_into(&mut a).expect("encode");
  ticked.save_state().save_into(&mut b).expect("encode");
  assert!(a == b, "tracing left the machine in another state");
}
