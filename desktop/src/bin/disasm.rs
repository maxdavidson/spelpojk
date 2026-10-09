//! Minimal disassembler using the engine's own decoder.
//! Usage: disasm <rom> <start-hex> <count> [--bank N]
//! Linear sweep from a CPU address (bank 0 fixed, or bank N for 0x4000+).
//! For reverse-engineering game logic during debugging sessions.

use spelpojk::instr::Instruction;

fn main() {
  let args: Vec<String> = std::env::args().collect();
  if args.len() < 4 {
    eprintln!("Usage: disasm <rom> <start-hex> <count> [--bank N]");
    std::process::exit(1);
  }
  let rom = std::fs::read(&args[1]).expect("failed to read ROM");
  let mut pc = u16::from_str_radix(args[2].trim_start_matches("0x"), 16)
    .expect("bad start address");
  let count: usize = args[3].parse().expect("bad count");
  let mut bank = 1u32;
  let mut i = 4;
  while i < args.len() {
    if args[i] == "--bank" {
      let Some(val) = args.get(i + 1) else {
        eprintln!("--bank needs a value");
        std::process::exit(1);
      };
      bank = val.parse().expect("bad bank");
      i += 1;
    }
    i += 1;
  }

  let byte_at = |addr: u16| -> u8 {
    let file = if addr < 0x4000 {
      addr as usize
    } else {
      (bank as usize) << 14 | ((addr - 0x4000) as usize)
    };
    // Out-of-range bank/address: past the file end. Report $FF like
    // open bus rather than panicking on an out-of-range index.
    rom.get(file).copied().unwrap_or(0xFF)
  };

  for _ in 0..count {
    let op = byte_at(pc);
    let o1 = byte_at(pc.wrapping_add(1));
    let o2 = byte_at(pc.wrapping_add(2));
    let instr = Instruction::decode(op, [o1, o2]);
    eprintln!("{pc:04X}: {op:02X} {o1:02X} {o2:02X}  {instr}");
    pc = pc.wrapping_add(u16::from(instr.size()));
  }
}
