# Micro-op CPU: draft plan (v2)

Status: draft, not started. Nothing here is implemented. Revised after hardware
and engineering review; items still unverified are marked **[verify]**.

## Goal

Replace instruction-atomic execution (`CPU::tick` runs an instruction, then the
rest of the machine advances by its total cycles) with a CPU that advances one
M-cycle at a time. Each opcode is a static sequence of micro-ops that matches the
hardware M-cycle pattern. Timer, PPU, APU and DMA then see every bus access at
its real position, which is what the Blargg `mem_timing`/`mem_timing2` and
Mooneye timing ROMs measure.

## Design

**Micro-ops are an enum, not function pointers** (matches `Instruction`; serde
friendly; exhaustively matched; tables are inspectable data).

```rust
enum MicroOp {
    FetchOpcode,                  // M1: read PC, PC += 1, magic counter
    ReadImm8(Tmp),                // read PC, PC += 1, into a temp byte
    Read8(Addr, Tmp),             // read from an address source into a temp
    Write8(Addr, Src8),           // write one byte
    Push(Src16),                  // SP -= 1, write high; SP -= 1, write low (two M-cycles)
    Pop(Dst16),                   // two reads, SP += 2
    Internal,                     // idle M-cycle, no bus access
    CondSkip { cond: Cond, skip: u8 },  // branch decision; skip N ops if not taken
    SetPc(PcSrc),                 // JP/JR/RET/RST/dispatch vector
    AluTemp(AluOp, Tmp),          // read-modify-write on a temp (INC (HL), CB (HL))
    Commit(Instruction),          // ALU and flags only; NO bus access
}
// Addr: BC, DE, HL, HL+, HL-, temp16, temp16 + 1, $FF00 + temp, $FF00 + C
// Src8/Src16/Dst16/PcSrc: registers, temps, SP low/high, vector address
```

- Per-opcode tables: `static BASE: [&[MicroOp]; 256]` and `static CB: [&[MicroOp]; 256]`.
- **`Commit` never touches the bus.** `exec` currently reaches the bus directly
  for `(HL)` operands, `push16`/`pop16` and `LD (HL+/-),A` style ops
  (`cpu.rs:284`, `292`, `357`, `365`, `919-937`, `1081-1085`). Those cases are
  moved into micro-ops, and `Commit` reads only temps and registers.
- **Memory access timing lives in the table.** Each `Read8`/`Write8`/`Push`
  names its M-cycle position, so the table itself is the timing spec.
- **Execution state** is the opcode bytes, a step index, and temp bytes. Only
  the in-progress instruction exists between M-cycles.
- **Device ticking**: each M-cycle advances the devices as follows.
  - Timer takes CPU T-cycles: `cpu_scaled` (`lib.rs:236` today).
  - PPU and APU take master-clock T-cycles: `MCycles::as_t(speed)`
    (`time.rs:16-73`). In double speed that is 2 T per M-cycle, not 4.

## Interrupts

- **Decision is at the instruction boundary only.** Devices tick per M-cycle and
  IF bits are set per M-cycle, but the CPU samples IE & IF once, when an
  instruction completes. This is how the hardware behaves, and Mooneye
  `intr_timing` depends on it.
- **Dispatch micro-ops (5 M-cycles):**
  1. `Internal`-like read of PC without increment (result discarded).
  2. `Internal`.
  3. Push PC high. Then **re-sample IE & IF**; if the pending interrupt was
     cancelled by this write, the dispatch vector becomes $0000.
  4. Push PC low. Clear the IF bit for the chosen source.
  5. `SetPc(vector)`.
  Mooneye `acceptance/interrupts/ie_push.s` tests the re-sample and cancel case.
- **EI latch** (`cpu.rs:677-680`) stays at instruction start. IME takes effect at
  the M1 of the instruction after EI, and the poll happens at the boundary after
  that instruction completes.

## HALT and STOP

- **HALT wake** likely costs one extra M-cycle before dispatch or fetch
  (SameBoy adds 4 T in its wake path). **[verify]** against Mooneye
  `halt_ime1_timing2`; the source URL returned 404 during review.
- **halt_bug** triggers when HALT executes with IME=0 and IE & IF ≠ 0 (Pan Docs).
  It does not depend on the wake path. The next fetch then does not increment PC.
- **STOP** on hardware is two bytes: $10 plus a padding byte, which is consumed.
  If IE & IF is pending on entry, the second byte executes as an opcode instead.
  STOP also resets DIV. The M-cycle count for the padding read is **[verify]**
  (optables says 1, SameBoy performs a real read).

## Engine and host-facing decisions

- **Public API stays at instruction boundaries.** `tick_cycles` and
  `tick_to_vblank` keep their budget loop, but the loop only tests the budget
  when `cpu.at_boundary()` is true. Overshoot is still at most one instruction,
  so `wasm/src/lib.rs:93-101` and `tests/system_mode.rs:86-89` keep working.
- `Engine::step_instruction()` (new) for TUI and debugger. `tui.rs:690-706`
  currently calls `tick_cycles(1)` and should move to it.
- `trace_instructions` (`lib.rs:284-420`) loops "step until boundary".
- **Save states:** `save_state(&self)` (`save_state.rs:370`) only runs at a
  boundary, so it does not change. `CpuSaveState` (`save_state.rs:34-50`) has no
  in-progress fields, so `SAVE_STATE_VERSION` stays 1. Mid-instruction saves are
  a separate, later decision that needs a version bump.
- **PC during a multi-M-cycle instruction** is the hardware value. Consumers that
  disassemble from `cpu_regs().pc` need a boundary check: `desktop/src/dbg.rs:183-193`,
  `mcp-gamebot/src/main.rs:455-476` (`step_until`), `tests/mooneye.rs:49`.
- **Frame-boundary consumers** rely on `tick_to_vblank` ending at a frame edge:
  `wasm/src/lib.rs:115`, `mcp-gamebot/src/main.rs:95-97`.

## Tests and tools affected

- `tests/video_atomicity.rs` (untracked) assumes `tick_cycles(100)` never
  overshoots an instruction. Re-check its premise.
- `tests/hdma.rs:189-198` pins exact budgets. `tests/system_mode.rs:101-135`
  compares engines at fixed budgets. `tests/small_regs.rs:98,121` polls PCM at
  4 T steps.
- `src/cpu.rs:110-140, 1367` call `tick` directly and need a "run one
  instruction" helper.
- `tests/blargg_instr_timing.rs` measures per-instruction totals and is not in
  any gate today. Add it to phase 0 and phase 3.
- `tests/opcode_reference.rs` is generated from `tools/opcodes.json`. STOP
  length changes mean regenerating that table, not editing three tests by hand.
  `tools/opcodes.json` cycle values are not trustworthy and are not used as an oracle.
- `desktop/src/dbg.rs:318-370` tests, `mcp-gamebot` tools, and the TUI all need
  a run after phase 3.

## Phases and gates

0. **Baseline.** On a clean worktree of `main`, run the full suite and record the
   exact pass list for every test file. Resolve Mooneye 16/51 vs 18/52
   (`docs/roadmap.md` vs `tests/mooneye.rs` header). Confirm BIT b,(HL) = 3 M
   (cpu.rs and Pan Docs agree; `opcodes.json` says 4 and is wrong). Decide STOP
   length. Gate: recorded baseline, no code changes.
1. **Tables, no runtime change.** Write `MicroOp` and the `BASE`/`CB` tables. Gate
   against hand-written per-opcode access traces (kind, address, M-cycle index),
   cross-checked against two independent sources (gbctr and SameBoy), not
   against `mem_timing2`, which only runs after phase 3.
2. **Parallel executor.** Add `CPU::step` alongside `tick`. Oracle is an
   **ordered bus-access trace** from an instrumented `Bus` (kind, address, value,
   M-cycle index), not final state. Final-state comparison misses double writes
   and wrong positions. Cover all 256 base and 256 CB opcodes with randomized
   registers and memory. Exclude HALT, STOP, interrupts, and the undefined
   opcodes (`exec` treats them as a 1-M NOP, `cpu.rs:781-783`). Keep random
   addresses out of IO and MBC ranges. Gate: zero trace diffs.
3. **Switch the engine.** Per-M-cycle device ticking in `tick_cycles`,
   `tick_to_vblank`, the HDMA drain, and `trace_instructions`. Gate is **no new
   failures versus the phase 0 baseline across the full suite**, plus fewer
   failures in the timing ROMs (`mem_timing`, `mem_timing2`, Mooneye timing set).
   Several of those ROMs fail today, so "zero failures" is not a usable gate.
   Also run a wasm performance check, since per-M-cycle device calls affect the
   iOS work.
4. **Interrupts and HALT as micro-ops.** Gates: Mooneye `intr_timing`,
   `reti_intr_timing`, `halt_ime*`, `ei_*`, `ie_push`, `cpu_interrupts`, plus the
   phase 3 gate.
5. **Remove `tick`.** Update `docs/roadmap.md`. Cite each table entry's timing
   source (Pan Docs, gbctr, SameBoy, Mooneye) in the table file.

## Risks

- EI, HALT, and halt_bug timing regressions (phase 4 is the hard part).
- Interrupt re-sample during the high push (`ie_push`) is easy to get wrong.
- Performance: more calls per instruction on wasm.
- DMA and HDMA reading through the same bus while the CPU is mid-instruction.
- Double speed: PPU and APU get half the T per M-cycle, which the timer does not.
- Save-state compatibility: boundary-only saves avoid it for now.
- `tools/opcodes.json` cycle data is not trustworthy; tables must be sourced
  independently.

## Decisions (resolved)

- **Phase 0 is complete.** Baseline recorded in `docs/micro-op-phase0-baseline.md`
  at HEAD: 194 passing, 46 failing (34 Mooneye, 6 `oam_bug`, 3 + 3 mem_timing).
- **BIT b,(HL)** is 3 M-cycles (12 T). `opcodes.json` was wrong; that file is gone.
- **STOP** is two bytes. The padding byte is consumed unless IE & IF is pending
  on entry, in which case it executes (SameBoy `stop()`). STOP's cycle cost stays
  at one M-cycle until a hardware source settles it.
- **Save states** are boundary-only in phase 3: the format and version 1 stay as
  they are, so existing saves keep loading.
- **Rollout** uses a parallel `CPU::step` path (phases 2 and 3), not a cargo feature.
- **Status:** phase 1 (tables, no runtime change) is the next step; not started.
