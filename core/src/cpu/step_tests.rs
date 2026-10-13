//! Phase 2 oracle: the micro-op executor (`CPU::step`) against the legacy
//! path (`CPU::tick`), and against the M-cycle positions of the expected
//! traces in `micro_expected.txt`.
//!
//! Each opcode runs from random state on two identical machines, once through
//! each path. The gate has three parts:
//! - the ordered accesses (kind, address, value) match, once the legacy poll
//!   of $FF0F and $FFFF is removed from its trace;
//! - the M-cycle count and the register, flag, PC, SP and WRAM state match;
//! - each access sits in the M-cycle the expected trace gives it.
//!
//! HALT, STOP, the undefined opcodes and the halt bug are not checked: halt
//! and dispatch stay on the legacy path until phase 4, STOP reads IE and IF
//! through the bus on the legacy path, and the undefined opcodes are not
//! instructions.

use super::*;
use crate::apu::APU;
use crate::bus::Access;
use crate::cartridge::Cartridge;
use crate::joypad::Joypad;
use crate::memory::Memory;
use crate::serial::Serial;
use crate::test_support::fix_header_checksum;
use crate::timer::Timer;
use std::cell::RefCell;

const EXPECTED: &str = include_str!("micro_expected.txt");

/// The fetches of a CB-prefixed instruction, M1 and M2. The rest of its trace
/// comes from its CB entry.
const CB_PREFIX: &str = "M1 F:PC ; M2 F:PC";

/// Random cases per opcode.
const CASES: usize = 24;

/// Undefined opcodes, which are not instructions.
const UNDEFINED: [u8; 11] = [
  0xD3, 0xDB, 0xDD, 0xE3, 0xE4, 0xEB, 0xEC, 0xED, 0xF4, 0xFC, 0xFD,
];

/// xorshift64: enough randomness for test states, and repeatable.
struct Rng(u64);

impl Rng {
  fn byte(&mut self) -> u8 {
    self.0 ^= self.0 << 13;
    self.0 ^= self.0 >> 7;
    self.0 ^= self.0 << 17;
    (self.0 >> 24) as u8
  }

  fn range(&mut self, lo: u8, hi: u8) -> u8 {
    lo + self.byte() % (hi - lo + 1)
  }
}

/// The starting state of one run, shared by both paths.
struct Case {
  /// A, F, B, C, D, E, H, L.
  regs: [u8; 8],
  sp: u16,
  /// The opcode and its operands, at $C000.
  code: [u8; 3],
  /// $C000 to $DFFF.
  wram: Vec<u8>,
}

/// Low bytes of an `$FF00 + n` address that the oracle never generates: IF
/// and IE (their polls are filtered from the legacy trace), and OAM DMA, whose
/// 160 transfer accesses are not part of the instruction's trace.
fn avoided(b: u8) -> bool {
  matches!(b, 0x0F | 0x46 | 0xFF)
}

/// Code for one opcode. A plain opcode gets two operand bytes. Its first byte
/// is never an avoided low byte, and its second byte makes any 16-bit address
/// point into WRAM. A CB opcode gets the prefix and the CB byte.
fn code_for(rng: &mut Rng, op: u8, cb: bool) -> [u8; 3] {
  if cb {
    return [0xCB, op, 0];
  }
  let o1 = loop {
    let b = rng.byte();
    if !avoided(b) {
      break b;
    }
  };
  [op, o1, rng.range(0xC1, 0xDE)]
}

fn random_case(rng: &mut Rng, code: [u8; 3]) -> Case {
  let mut regs = [0u8; 8];
  for r in &mut regs {
    *r = rng.byte();
  }
  // F's low nibble is always clear.
  regs[1] &= 0xF0;
  // B, D and H hold the high byte of BC, DE and HL: keep them in WRAM.
  regs[2] = rng.range(0xC1, 0xDE);
  regs[4] = rng.range(0xC1, 0xDE);
  regs[6] = rng.range(0xC1, 0xDE);
  // C is the low byte of the $FF00+C address: keep it off IF, IE and OAM DMA.
  regs[3] = loop {
    let c = rng.byte();
    if !avoided(c) {
      break c;
    }
  };
  let sp = u16::from_be_bytes([rng.range(0xC1, 0xDE), rng.byte()]);
  let wram = (0..0x2000).map(|_| rng.byte()).collect();
  Case {
    regs,
    sp,
    code,
    wram,
  }
}

/// Every device behind the bus, owned, so one run can borrow them all.
struct Machine {
  cpu: CPU,
  cart: Cartridge,
  joy: Joypad,
  apu: APU,
  timer: Timer,
  serial: Serial,
  mem: Memory,
}

fn machine(case: &Case) -> Machine {
  let mut rom = vec![0u8; 32 * 1024];
  fix_header_checksum(&mut rom);
  let mut mem = Memory::new_in_mode(SystemMode::Dmg);
  for (i, &b) in case.wram.iter().enumerate() {
    mem.write(0xC000 + i as u16, b);
  }
  for (i, &b) in case.code.iter().enumerate() {
    mem.write(0xC000 + i as u16, b);
  }
  let mut cpu = CPU::new_in_mode(SystemMode::Dmg);
  cpu.pc = 0xC000;
  cpu.sp = case.sp;
  let r = case.regs;
  cpu.a = r[0];
  cpu.f = Flags::from_bits_truncate(r[1]);
  cpu.b = r[2];
  cpu.c = r[3];
  cpu.d = r[4];
  cpu.e = r[5];
  cpu.h = r[6];
  cpu.l = r[7];
  Machine {
    cpu,
    cart: Cartridge::try_new(rom).expect("valid test ROM"),
    joy: Joypad::new(),
    apu: APU::new(SystemMode::Dmg),
    timer: Timer::new_in_mode(SystemMode::Dmg),
    serial: Serial::new_in_mode(SystemMode::Dmg),
    mem,
  }
}

/// Run the legacy path. Its trace drops the interrupt poll of $FF0F and $FFFF,
/// which only RETI reaches here (IE is zero in every case).
fn run_legacy(m: &mut Machine) -> (Vec<Access>, u32) {
  let log = RefCell::new(Vec::new());
  let mut bus = Bus::new(
    &mut m.joy,
    &mut m.apu,
    &mut m.timer,
    &mut m.serial,
    &mut m.cart,
    &mut m.mem,
  )
  .logging(&log);
  let cost = m.cpu.tick(&mut bus).0;
  drop(bus);
  let trace = log
    .into_inner()
    .into_iter()
    .filter(|a| a.addr != 0xFF0F && a.addr != 0xFFFF)
    .collect();
  (trace, cost)
}

fn run_step(m: &mut Machine) -> (Vec<Access>, u32) {
  let log = RefCell::new(Vec::new());
  let mut bus = Bus::new(
    &mut m.joy,
    &mut m.apu,
    &mut m.timer,
    &mut m.serial,
    &mut m.cart,
    &mut m.mem,
  )
  .logging(&log);
  let cost = m.cpu.step(&mut bus).0;
  drop(bus);
  (log.into_inner(), cost)
}

/// The M-cycle of each access in an expected trace, for the branch the flags
/// select. `body` is an entry body from `micro_expected.txt`.
fn expected_positions(body: &str, flags: Flags) -> Vec<u32> {
  let trace = match body.strip_prefix("cond ") {
    Some(rest) => {
      let (gate, rest) = rest.split_once(" :: ").expect("cond body");
      let (taken, not_taken) = rest.split_once(" || ").expect("cond branches");
      let holds = match gate {
        "NZ" => !flags.contains(Flags::Z),
        "Z" => flags.contains(Flags::Z),
        "NC" => !flags.contains(Flags::C),
        "C" => flags.contains(Flags::C),
        other => panic!("unexpected gate {other}"),
      };
      if holds { taken } else { not_taken }
    }
    None => body,
  };
  if trace == "(none)" {
    return Vec::new();
  }
  let mut positions = Vec::new();
  for group in trace.split(" ; ") {
    let (m_text, items) = group.split_once(' ').expect("M-cycle group");
    let m: u32 = m_text[1..].parse().expect("M-cycle number");
    for item in items.split(", ") {
      if item.starts_with("F:")
        || item.starts_with("R:")
        || item.starts_with("W:")
      {
        positions.push(m);
      }
    }
  }
  positions
}

fn assert_same_state(a: &CPU, b: &CPU, what: &str) {
  assert_eq!(
    (a.a, a.f.bits(), a.b, a.c, a.d, a.e, a.h, a.l),
    (b.a, b.f.bits(), b.b, b.c, b.d, b.e, b.h, b.l),
    "{what}: registers"
  );
  assert_eq!((a.sp, a.pc), (b.sp, b.pc), "{what}: SP and PC");
  assert_eq!(
    (a.ime, a.ime_pending, a.halt, a.halt_bug),
    (b.ime, b.ime_pending, b.halt, b.halt_bug),
    "{what}: interrupt state"
  );
}

fn same_wram(a: &Memory, b: &Memory) -> bool {
  (0xC000..=0xDFFF).all(|addr| a.read(addr) == b.read(addr))
}

/// Check one run of `body` (the expected entry for `kind` and `op`).
fn check(kind: &str, op: u8, body: &str, rng: &mut Rng) {
  let cb = kind == "CB";
  let code = code_for(rng, op, cb);
  let case = random_case(rng, code);
  let what = format!("{kind} {op:#04X}");
  let mut legacy = machine(&case);
  let mut stepped = machine(&case);
  let (legacy_trace, legacy_cost) = run_legacy(&mut legacy);
  let (step_trace, step_cost) = run_step(&mut stepped);

  let flags = Flags::from_bits_truncate(case.regs[1]);
  let mut positions = if cb {
    expected_positions(CB_PREFIX, flags)
  } else {
    Vec::new()
  };
  positions.extend(expected_positions(body, flags));

  let strip = |t: &[Access]| -> Vec<(bool, u16, u8)> {
    t.iter().map(|a| (a.write, a.addr, a.value)).collect()
  };
  assert_eq!(strip(&step_trace), strip(&legacy_trace), "{what}: accesses");
  assert_eq!(step_cost, legacy_cost, "{what}: M-cycles");
  let step_positions: Vec<u32> = step_trace.iter().map(|a| a.m).collect();
  assert_eq!(step_positions, positions, "{what}: M-cycle positions");
  assert_same_state(&legacy.cpu, &stepped.cpu, &what);
  assert!(same_wram(&legacy.mem, &stepped.mem), "{what}: WRAM");
}

#[test]
fn every_opcode_matches_the_legacy_path() {
  let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
  let mut checked = 0usize;
  for line in EXPECTED.lines() {
    if line.starts_with('#') || line.trim().is_empty() {
      continue;
    }
    let (head, rest) = line.split_once(" :: ").expect("trace separator");
    let mut words = head.split(' ');
    let kind = words.next().expect("kind");
    let op = u8::from_str_radix(
      words.next().expect("opcode").trim_start_matches("0x"),
      16,
    )
    .expect("hex opcode");
    let body = rest.split("  # cite").next().expect("body").trim_end();
    // BASE 0xCB is only the prefix: each CB row is checked with it.
    // HALT and STOP are not in phase 2; the undefined opcodes are not
    // instructions.
    if kind == "BASE"
      && (op == 0xCB || op == 0x10 || op == 0x76 || UNDEFINED.contains(&op))
    {
      continue;
    }
    for _ in 0..CASES {
      check(kind, op, body, &mut rng);
      checked += 1;
    }
  }
  // 256 CB rows, and the base opcodes less 0xCB, HALT, STOP and the undefined
  // ones, each with CASES random states.
  assert_eq!(checked, (256 + 256 - 3 - UNDEFINED.len()) * CASES);
}
