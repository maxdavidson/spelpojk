#!/usr/bin/env python3
"""Generate the Game Boy opcode reference artifacts from tools/opcodes.json.

Source of truth: lmmendes/game-boy-opcodes (pastraiser.com data).

Outputs:
  tools/opcode_table.txt    human-readable reference (512 entries)
  core/src/tests/opcode_reference.rs integration test pinning decode() + size() + Display
  tools/generated_decode.rs Rust match arms for Instruction::decode

Run: python3 tools/gen_opcodes.py
"""
import json
import os

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
D = json.load(open(os.path.join(ROOT, "tools", "opcodes.json")))

# ---- canonical register/alu/cond tables ---------------------------------
REG8 = ["B", "C", "D", "E", "H", "L", "(HL)", "A"]
REG8_RUST = ["B", "C", "D", "E", "H", "L", "Hl", "A"]
ALU = {"ADD": "Add", "ADC": "Adc", "SUB": "Sub", "SBC": "Sbc",
       "AND": "And", "XOR": "Xor", "OR": "Or", "CP": "Cp"}
COND = {"NZ": "Nz", "Z": "Z", "NC": "Nc", "C": "C"}
CBFN = {"RLC": "Rlc", "RRC": "Rrc", "RL": "Rl", "RR": "Rr",
        "SLA": "Sla", "SRA": "Sra", "SWAP": "Swap", "SRL": "Srl"}

# ---- operand values used in the reference test --------------------------
D8 = 0x13          # immediate byte
R8 = -5            # signed offset (0xFB)
# The 16-bit immediate value is 0x13a9. In little-endian memory order the
# low byte (0xa9) comes first, so ops = [A16_LO, A16_HI].
A16_LO, A16_HI = 0xA9, 0x13   # value 0x13a9


def rust8(name: str) -> str:
    return REG8_RUST[REG8.index(name)]


def rust_str(s: str) -> str:
    return f'"{s}"'


# ---- Rust decode expression for one JSON entry ---------------------------
def rust_expr(op: int, m: str, o1, o2) -> str:
    if m == "NOP":
        return "Instruction::Nop"
    if m == "LD":
        if o1 in ("BC", "DE", "HL", "SP") and o2 == "d16":
            return f"Instruction::LdRrN16(Reg16::{o1}, n16)"
        if o1 == "(BC)" and o2 == "A":
            return "Instruction::LdBCA"
        if o1 == "(DE)" and o2 == "A":
            return "Instruction::LdDEA"
        if o1 in REG8 and o2 == "d8":
            return f"Instruction::LdR8N(Reg8::{rust8(o1)}, n8)"
        if o1 == "A" and o2 == "(BC)":
            return "Instruction::LdABC"
        if o1 == "A" and o2 == "(DE)":
            return "Instruction::LdADE"
        if o1 == "A" and o2 == "(HL+)":
            return "Instruction::LdAHlInc"
        if o1 == "A" and o2 == "(HL-)":
            return "Instruction::LdAHlDec"
        if o1 == "(HL+)" and o2 == "A":
            return "Instruction::LdHlIncA"
        if o1 == "(HL-)" and o2 == "A":
            return "Instruction::LdHlDecA"
        if o1 == "(a16)" and o2 == "SP":
            return "Instruction::LdA16Sp(n16)"
        if o1 == "(a16)" and o2 == "A":
            return "Instruction::LdA16R(n16)"
        if o1 == "A" and o2 == "(a16)":
            return "Instruction::LdRA16(n16)"
        if o1 == "(C)" and o2 == "A":
            return "Instruction::LdhCStore(n8)"
        if o1 == "A" and o2 == "(C)":
            return "Instruction::LdhCLoad(n8)"
        if o1 == "HL" and o2 == "SP+r8":
            return "Instruction::LdHlSpR8(n8 as i8)"
        if o1 == "SP" and o2 == "HL":
            return "Instruction::LdSpHl"
        if o1 in REG8 and o2 in REG8:  # 0x40-0x7F block
            return f"Instruction::LdR8R8(Reg8::{rust8(o1)}, Reg8::{rust8(o2)})"
    if m == "LDH":
        if o1 == "(a8)" and o2 == "A":
            return "Instruction::LdhStore(n8)"
        if o1 == "A" and o2 == "(a8)":
            return "Instruction::LdhLoad(n8)"
    if m in ALU:
        if o1 == "A" and o2 in REG8:
            return f"Instruction::AluR8(Alu::{ALU[m]}, Reg8::{rust8(o2)})"
        if "d8" in (o1, o2):
            return f"Instruction::AluN(Alu::{ALU[m]}, n8)"
    if m == "INC":
        if o1 in ("BC", "DE", "HL"):
            return f"Instruction::IncRr(Reg16::{o1})"
        if o1 == "SP":
            return "Instruction::IncSp"
        return f"Instruction::IncR8(Reg8::{rust8(o1)})"
    if m == "DEC":
        if o1 in ("BC", "DE", "HL"):
            return f"Instruction::DecRr(Reg16::{o1})"
        if o1 == "SP":
            return "Instruction::DecSp"
        return f"Instruction::DecR8(Reg8::{rust8(o1)})"
    if m == "ADD":
        if o1 == "HL":
            return f"Instruction::AddHl(Reg16::{o2})"
        if o1 == "SP":
            return "Instruction::AddSp(n8 as i8)"
    if m == "JR":
        if o1 == "r8":
            return "Instruction::Jr(n8 as i8)"
        return f"Instruction::JrCond(Cond::{COND[o1]}, n8 as i8)"
    if m == "RET":
        if o1 is None:
            return "Instruction::Ret"
        return f"Instruction::RetCond(Cond::{COND[o1]})"
    if m == "RETI":
        return "Instruction::Reti"
    if m == "JP":
        if o1 in COND:
            return f"Instruction::JpCond(Cond::{COND[o1]}, n16)"
        if o1 == "(HL)":
            return "Instruction::JpHl"
        return "Instruction::Jp(n16)"
    if m == "CALL":
        if o1 in COND:
            return f"Instruction::CallCond(Cond::{COND[o1]}, n16)"
        return "Instruction::Call(n16)"
    if m in ("PUSH", "POP"):
        return f"Instruction::{m.lower()}(Reg16::{o1})"
    if m == "RST":
        return f"Instruction::Rst(0x{int(o1.rstrip('Hh'), 16):02x})"
    if m in ("STOP", "DI", "EI", "DAA", "CPL", "SCF", "CCF"):
        return f"Instruction::{m.lower()}"
    if m in ("RLCA", "RRCA", "RLA", "RRA"):
        return f"Instruction::{m.lower()}"
    if m == "HALT":
        return "Instruction::Halt"
    raise ValueError(f"unmapped: {op:#04x} {m} {o1} {o2}")


# ---- canonical display text for one JSON entry ---------------------------
def text(m: str, o1, o2) -> str:
    if m == "NOP":
        return "NOP"
    if m == "LD":
        if o2 == "d16":
            return f"LD {o1},0x{A16_HI:02x}{A16_LO:02x}"
        if o1 in ("(BC)", "(DE)") and o2 == "A":
            return f"LD {o1},A"
        if o1 in REG8 and o2 == "d8":
            return f"LD {o1},0x{D8:02x}"
        if o1 == "A" and o2 in ("(BC)", "(DE)", "(HL+)", "(HL-)"):
            return f"LD A,{o2}"
        if o1 in ("(HL+)", "(HL-)") and o2 == "A":
            return f"LD {o1},A"
        if o1 == "(a16)" and o2 == "SP":
            return f"LD (0x{A16_HI:02x}{A16_LO:02x}),SP"
        if o1 == "(a16)" and o2 == "A":
            return f"LD (0x{A16_HI:02x}{A16_LO:02x}),A"
        if o1 == "A" and o2 == "(a16)":
            return f"LD A,(0x{A16_HI:02x}{A16_LO:02x})"
        if o1 == "(C)" and o2 == "A":
            return "LD (C),A"
        if o1 == "A" and o2 == "(C)":
            return "LD A,(C)"
        if o1 == "HL" and o2 == "SP+r8":
            return f"LD HL,SP{R8:+d}"
        if o1 == "SP" and o2 == "HL":
            return "LD SP,HL"
        if o1 in REG8 and o2 in REG8:
            return f"LD {o1},{o2}"
    if m == "LDH":
        if o1 == "(a8)":
            return f"LD (ff{D8:02x}),A"
        return f"LD A,(ff{D8:02x})"
    if m in ALU and m != "ADD":  # ADD HL,rr / ADD SP,r8 handled below
        # The JSON is inconsistent: ADD/ADC/SBC carry 'A' in operand1 and the
        # real operand in operand2, while SUB/AND/XOR/OR/CP put the operand
        # directly in operand1 (so 'SUB A' has operand1='A'). Normalize to
        # "M A,<op>".
        op = o2 if m in ("ADC", "SBC") else o1
        if op == "d8":
            return f"{m} A,0x{D8:02x}"
        return f"{m} A,{op}"
    if m in ("INC", "DEC"):
        return f"{m} {o1}"
    if m == "ADD":
        if o1 == "HL":
            return f"ADD HL,{o2}"
        if o1 == "SP":
            return f"ADD SP,{R8:+d}"
        if o2 == "d8":
            return f"ADD A,0x{D8:02x}"
        return f"ADD A,{o2}"
    if m == "JR":
        if o1 == "r8":
            return f"JR {R8:+d}"
        return f"JR {o1},{R8:+d}"
    if m == "RET":
        if o1 is None:
            return "RET"
        return f"RET {o1}"
    if m == "JP":
        if o1 in COND:
            return f"JP {o1},0x{A16_HI:02x}{A16_LO:02x}"
        if o1 == "(HL)":
            return "JP (HL)"
        return f"JP 0x{A16_HI:02x}{A16_LO:02x}"
    if m == "CALL":
        if o1 in COND:
            return f"CALL {o1},0x{A16_HI:02x}{A16_LO:02x}"
        return f"CALL 0x{A16_HI:02x}{A16_LO:02x}"
    if m in ("PUSH", "POP"):
        return f"{m} {o1}"
    if m == "RST":
        return f"RST 0x{int(o1.rstrip('Hh'), 16):02x}"
    if m == "RETI":
        return "RETI"
    if m in ("STOP", "DI", "EI", "DAA", "CPL", "SCF", "CCF"):
        return m
    if m in ("RLCA", "RRCA", "RLA", "RRA"):
        return m
    if m == "HALT":
        return "HALT"
    raise ValueError(f"unmapped text: {m} {o1} {o2}")


def cb_text(m: str, o1, o2) -> str:
    if m in CBFN:
        return f"{m} {o1}"
    # BIT/SET/RES: operand1 is the bit index, operand2 is the register.
    return f"{m} {o1},{o2}"


# ---- operand bytes for the reference test --------------------------------
def entry_ops(m: str, o1, o2):
    if o2 == "d16" or (m in ("JP", "CALL")) or "(a16)" in (o1, o2):
        return (A16_LO, A16_HI)
    if "d8" in (o1, o2) or "(a8)" in (o1, o2):
        return (D8, 0)
    if o1 == "r8" or o2 in ("r8", "SP+r8"):
        return (R8 & 0xFF, 0)
    return (0, 0)


# ---- collect entries ------------------------------------------------------
unprefixed = D["unprefixed"]
cb = D["cbprefixed"]

entries = []  # (op, sub, text, size, ops)
for op in range(256):
    if op == 0xCB:
        continue  # covered by the 256 CB sub-opcode entries below
    key = f"0x{op:02x}"
    e = unprefixed.get(key)
    if e is None:
        entries.append((op, 0, f"UNDEF 0x{op:02x}", 1, (0, 0)))
        continue
    m, o1, o2 = e["mnemonic"], e.get("operand1"), e.get("operand2")
    entries.append((op, 0, text(m, o1, o2), e["length"], entry_ops(m, o1, o2)))

for sub in range(256):
    e = cb[f"0x{sub:02x}"]
    m, o1, o2 = e["mnemonic"], e.get("operand1"), e.get("operand2")
    entries.append((0xCB, sub, cb_text(m, o1, o2), e["length"], (sub, 0)))

# sanity: the eleven undefined opcodes
undefined = [op for op in range(256) if f"0x{op:02x}" not in unprefixed]
expected_undefined = [0xD3, 0xDB, 0xDD, 0xE3, 0xE4, 0xEB, 0xEC, 0xED,
                      0xF4, 0xFC, 0xFD]
assert sorted(undefined) == expected_undefined, f"unexpected undefined set: {undefined}"

# ---- emit tools/opcode_table.txt -----------------------------------------
lines = []
for i, (op, sub, t, size, _) in enumerate(entries):
    if op == 0xCB:
        lines.append(f"cb {sub:02x} {t} len={size}")
    else:
        lines.append(f"{op:02x} {t} len={size}")
with open(os.path.join(ROOT, "tools", "opcode_table.txt"), "w") as f:
    f.write("\n".join(lines) + "\n")

# ---- emit core/src/tests/opcode_reference.rs --------------------------------------
ref = []
ref.append('//! Reference table generated from `tools/opcodes.json` — do not edit by hand.')
ref.append('//! Regenerate with: `python3 tools/gen_opcodes.py`')
ref.append('//! Every one of the 512 opcodes (256 base + 256 CB) is pinned here:')
ref.append('//! `decode` must produce the canonical Display text and size from the JSON.')
ref.append("")
ref.append("use crate::instr::Instruction;")
ref.append("")
ref.append("// (op, sub, operand_bytes, expected_display, size)")
ref.append("const TABLE: &[(u8, u8, [u8; 2], &str, u8)] = &[")
for op, sub, t, size, ops in entries:
    ref.append(f"  ({op:#04x}, {sub:#04x}, [{ops[0]:#04x}, {ops[1]:#04x}], "
               f"{rust_str(t)}, {size}),")
ref.append("];")
ref.append("")
ref.append("#[test]")
ref.append("fn opcode_reference_table() {")
ref.append("  for (op, sub, ops, expected, size) in TABLE {")
ref.append("    let mut operands = *ops;")
ref.append("    if *op == 0xCB {")
ref.append("      operands[0] = *sub;")
ref.append("    }")
ref.append("    let instr = Instruction::decode(*op, operands);")
ref.append("    assert_eq!(instr.size(), *size,")
ref.append('      \"size mismatch for op={:#04x} sub={:#04x}\", op, sub);')
ref.append("    assert_eq!(instr.to_string(), *expected,")
ref.append('      \"display mismatch for op={:#04x} sub={:#04x}: got {instr}\", op, sub);')
ref.append("    let encoded: Vec<u8> = instr.encoding().collect();")
ref.append("    let mut expected_bytes = vec![*op];")
ref.append("    expected_bytes.extend_from_slice(&operands[..*size as usize - 1]);")
ref.append("    assert_eq!(encoded, expected_bytes,")
ref.append('      "encode mismatch for op={op:#04x} sub={sub:#04x}");')
ref.append("  }")
ref.append("}")
with open(os.path.join(ROOT, "tests", "opcode_reference.rs"), "w") as f:
    f.write("\n".join(ref) + "\n")

# ---- emit core/src/opcode_flags_table.rs --------------------------------------
# The JSON "flags" array is 4 positional slots [Z, N, H, C]. Each slot is one
# of: "-" (unchanged), "0" (cleared), "1" (set), or a flag letter Z/N/H/C
# (computed / data-dependent). We pack each slot into 2 bits:
#   0b00 = unchanged ("-")   0b01 = set ("1")
#   0b10 = cleared ("0")     0b11 = computed (letter)
# Slot i occupies bits [2i, 2i+1]; Z=slot0, N=slot1, H=slot2, C=slot3.
def flag_code(c):
    if c == '-':
        return 0
    if c == '1':
        return 1
    if c == '0':
        return 2
    return 3  # a flag letter (Z/N/H/C) => computed / data-dependent


def pack_flags(flags):
    spec = 0
    for i, c in enumerate(flags):
        spec |= flag_code(c) << (i * 2)
    return spec


# Known pastraiser data quirk: SRA's C flag is the shifted-out bit (bit 0),
# i.e. data-dependent, not "always cleared". REFORGE (Z00C) and RGBDS agree.
# Override the C slot (index 3) to "computed" for CB SRA (sub 0x28-0x2F).
def correct_flags(op, sub, flags):
    if op == 0xCB and 0x28 <= sub <= 0x2F:
        f = list(flags)
        f[3] = 'C'  # C is computed (shifted-out bit) for SRA
        return f
    return flags


flag_lines = []
for op, sub, _t, _size, ops in entries:
    if op == 0xCB:
        flags = correct_flags(op, sub, cb[f"0x{sub:02x}"]["flags"])
    else:
        e = unprefixed.get(f"0x{op:02x}")
        # The eleven undefined opcodes behave as NOP: no flags affected.
        flags = correct_flags(op, sub, e["flags"] if e else ['-', '-', '-', '-'])
    flag_lines.append(
        f"  ({op:#04x}, {sub:#04x}, {ops[0]:#04x}, {ops[1]:#04x}, "
        f"{pack_flags(flags):#04x}),")

ft = []
ft.append('// Generated by tools/gen_opcodes.py from `tools/opcodes.json` — do not edit by hand.')
ft.append('// Regenerate with: `python3 tools/gen_opcodes.py`')
ft.append('')
ft.append('// Flag spec: 2 bits per flag packed into a u8, slot order [Z, N, H, C]:')
ft.append('//   0b00 = unchanged ("-")   0b01 = set ("1")')
ft.append('//   0b10 = cleared ("0")     0b11 = computed (data-dependent)')
ft.append('//')
ft.append('// (op, sub, operand1, operand2, flags_spec)')
ft.append('pub const FLAG_TABLE: &[(u8, u8, u8, u8, u8)] = &[')
ft.extend(flag_lines)
ft.append('];')
with open(os.path.join(ROOT, "src", "opcode_flags_table.rs"), "w") as f:
    f.write("\n".join(ft) + "\n")

# ---- emit tools/generated_decode.rs --------------------------------------
g = []
g.append("// Generated by tools/gen_opcodes.py — review before pasting into core/src/instr.rs.")
g.append("match op {")
for i, (op, sub, t, size, ops) in enumerate(entries):
    if op == 0xCB:
        continue
    e = unprefixed.get(f"0x{op:02x}")
    if e is None:
        continue  # emitted in the undefined arm
    if 0x40 <= op <= 0xBF:
        continue  # emitted as range arms
    m, o1, o2 = e["mnemonic"], e.get("operand1"), e.get("operand2")
    g.append(f"  0x{op:02X} => {rust_expr(op, m, o1, o2)},")
g.append("  // 0x40-0x7F: LD d,m")
g.append("  0x40..=0x7F => {")
g.append("    let d = REG8[((op >> 3) & 7) as usize];")
g.append("    let s = REG8[(op & 7) as usize];")
g.append("    Instruction::LdR8R8(d, s)")
g.append("  }")
g.append("  // 0x80-0xBF: ALU A,r")
g.append("  0x80..=0xBF => {")
g.append("    let a = ALU[((op >> 3) & 7) as usize];")
g.append("    let s = REG8[(op & 7) as usize];")
g.append("    Instruction::AluR8(a, s)")
g.append("  }")
g.append("  // CB prefix: sub-opcode in operands[0]")
g.append("  0xCB => {")
g.append("    let sub = n8;")
g.append("    let r = REG8[(sub & 7) as usize];")
g.append("    let cb = if sub < 0x40 {")
g.append("      match (sub >> 3) & 7 {")
g.append("        0 => CbOp::Rlc,")
g.append("        1 => CbOp::Rrc,")
g.append("        2 => CbOp::Rl,")
g.append("        3 => CbOp::Rr,")
g.append("        4 => CbOp::Sla,")
g.append("        5 => CbOp::Sra,")
g.append("        6 => CbOp::Swap,")
g.append("        _ => CbOp::Srl,")
g.append("      }")
g.append("    } else if sub < 0x80 {")
g.append("      CbOp::Set((sub >> 3) & 7)")
g.append("    } else if sub < 0xC0 {")
g.append("      CbOp::Bit((sub >> 4) & 7)")
g.append("    } else {")
g.append("      CbOp::Res((sub >> 3) & 7)")
g.append("    };")
g.append("    Instruction::Cb(cb, r)")
g.append("  }")
g.append("  // The eleven opcodes undefined on the Game Boy.")
g.append("  0xD3 | 0xDB | 0xDD | 0xE3 | 0xE4 | 0xEB | 0xEC | 0xED | 0xF4 | 0xFC | 0xFD => {")
g.append("    Instruction::Undefined(op)")
g.append("  }")
g.append("}")
with open(os.path.join(ROOT, "tools", "generated_decode.rs"), "w") as f:
    f.write("\n".join(g) + "\n")

print(f"wrote {len(entries)} entries (256 base + 256 cb)")
print(f"undefined opcodes: {[hex(o) for o in undefined]}")
