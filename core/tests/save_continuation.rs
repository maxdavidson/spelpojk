//! A save state taken partway through a run resumes exactly as the
//! uninterrupted run does. The save here is taken mid-transfer on the link
//! cable, so the in-flight serial byte has to survive the round trip too.

use spelpojk::Engine;

const ROM: &[u8] = include_bytes!("roms/blargg/instr_timing.gb");

/// Step the engine in small increments until a serial transfer is in flight
/// (SC bit 7 set), so the save lands mid-transfer.
fn run_into_transfer(emu: &mut Engine) {
  for _ in 0..1_000_000 {
    if emu.read(0xFF02) & 0x80 != 0 {
      return;
    }
    emu.tick_cycles(7);
  }
  panic!("the ROM never started a serial transfer");
}

#[test]
fn a_save_taken_mid_transfer_resumes_identically() {
  let mut reference = Engine::try_new(ROM).expect("valid ROM");
  run_into_transfer(&mut reference);
  let state = reference.save_state();

  let mut resumed = Engine::try_new(ROM).expect("valid ROM");
  resumed.load_state(state).expect("same ROM and mapper");

  reference.tick_cycles(300_000);
  resumed.tick_cycles(300_000);

  assert_eq!(reference.take_serial(), resumed.take_serial());
  assert!(
    reference.completed_frame() == resumed.completed_frame(),
    "the frame published after the restore differs"
  );
  let (mut a, mut b) = (Vec::new(), Vec::new());
  reference.save_state().save_into(&mut a).expect("encode");
  resumed.save_state().save_into(&mut b).expect("encode");
  assert!(a == b, "the engines diverged after the restore");
}
