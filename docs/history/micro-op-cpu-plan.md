# Micro-op CPU: plan (v6)

Status: draft, not started. Nothing here is implemented. v6 folds in the third
review of v5 (see Round 3 in the Review log). Items still unverified are marked
**[verify]**.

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
    FetchOpcode { inc_pc: bool },  // M1 of every instruction: read PC; PC += 1 unless inc_pc is false (halt_bug)
    FetchCb,                       // M2 of CB-prefixed ops: the second opcode byte; switches to the CB table
    ReadImm8(Tmp),                 // read PC, PC += 1, into a temp byte
    Read8(Addr, Tmp),              // read from an address source into a temp
    Write8(Addr, Src8),            // write one byte
    PushHi(Src16),                 // SP -= 1; write the high byte
    PushLo(Src16),                 // SP -= 1; write the low byte
    PopLo(Tmp),                    // read SP into a temp; SP += 1
    PopHi(Tmp),                    // read SP into a temp; SP += 1
    Internal,                      // idle M-cycle, no bus access
    CondSkip { cond: Cond, skip: u8 },  // branch decision; skip N ops if not taken
    SetPc(PcSrc),                  // JP/JR/RET/RST; PcSrc includes PcPlusTemp (JR)
    AluTemp(AluOp, Tmp),           // read-modify-write on a temp (INC (HL), CB (HL))
    SampleIrq,                     // reads IE & IF with no bus access; sets the flag that Cond::IrqClear tests
    Dispatch,                      // interrupt vector resolve, IF clear, IME clear (see Interrupts)
    StopEffect,                    // speed switch (bus.perform_speed_switch); DIV reset (phase 4)
    Commit,                        // ALU and flags only; NO bus access; operand-free (see below)
}
// Cond: Z/C conditions for JP/JR/CALL/RET, plus IrqClear (true when SampleIrq
// found no IE & IF bit set; used by STOP). IrqClear has "clear" polarity so the
// skip-if-not-taken rule of CondSkip holds without a second variant.
// Addr: BC, DE, HL, HL+, HL-, Pc, temp16, temp16 + 1, $FF00 + temp, $FF00 + C
// Src8/Src16/PcSrc: registers, temps, SP low/high, vector address, PcPlusTemp
```

- Per-opcode tables: `static BASE: [&[MicroOp]; 256]` and `static CB: [&[MicroOp]; 256]`.
- **Cost.** Each variant has a fixed cost, so a table entry cannot change it:
  - **1 M-cycle:** `FetchOpcode`, `FetchCb`, `ReadImm8`, `Read8`, `Write8`,
    `PushHi`, `PushLo`, `PopLo`, `PopHi`, `Internal`.
  - **0 M-cycles, folded into the M-cycle of the op before it:** `CondSkip`
    (control only), `SetPc`, `SampleIrq` (flag only), `Commit` (ALU only),
    `StopEffect`. `StopEffect` folds into the padding read when nothing is
    pending, and into M1 when something is pending, because `CondSkip` skips
    the padding read on that path **[verify]**.
  - **0 M-cycles, always:** `AluTemp`. `INC (HL)` is fetch, read, write, and the
    ALU step sits between the read and the write without taking an M-cycle.
  - **0 M-cycles, folded into a named M-cycle:** `Dispatch` (in the `PushLo`
    M-cycle, see Interrupts).

  Push and Pop are split into one-cycle halves, so there is no two-cycle op. The
  M-cycle index is the running total of costs, not the step index. Every table
  starts with `FetchOpcode` (1 M-cycle), so a 0-cost op always has an M-cycle to
  fold into.
- **`Commit` is operand-free.** `Instruction` variants carry operands (`LdhStore(u8)`,
  `Jp(u16)`, `JrCond(Cond, i8)`), and those values only exist after the `ReadImm8`
  and `Read8` steps have run. A static table cannot hold them. At run time `Commit`
  re-decodes the opcode (kept in execution state, with a CB flag) through
  `Instruction::decode` with the temps filled in, then applies the ALU and flag
  effect. The phase 1 table therefore encodes the bus-access shape and the cost of
  each entry, not the operand values.
- **`Commit` never touches the bus.** `exec` currently reaches the bus directly
  for `(HL)` operands, `push16`/`pop16` and `LD (HL+/-),A` style ops
  (`cpu/regs.rs:36-49`, `cpu/regs.rs:101-115`, `cpu/exec.rs:158-181`). Those
  cases are moved into micro-ops, and `Commit` reads only temps and registers.
- **IE and IF sampling without a bus access.** `irq_pending` (`cpu/interrupts.rs:11-13`)
  and STOP's check (`cpu/exec.rs:45`) currently read $FF0F and $FFFF through
  `Bus::read`. `SampleIrq` reads the IE and IF registers directly, so HALT, STOP
  and dispatch never produce a bus access for it.
- **Memory access timing lives in the table.** Each `Read8`/`Write8`/`PushHi`/`PushLo`
  names its M-cycle position through the running cost, so the table itself is the
  timing spec.
- **Execution state** is the opcode bytes, a step index, and temp bytes. Only
  the in-progress instruction exists between M-cycles.
- **Device ticking**: each M-cycle advances the devices as follows.
  - Timer and serial take CPU T-cycles: `cpu_scaled` (`engine/tick.rs:33-34`).
    Serial is on the CPU clock with the timer.
  - PPU and APU take master-clock T-cycles: `MCycles::as_t(speed)`
    (`time.rs:69-83`). In double speed that is 2 T per M-cycle, not 4.

## Interrupts

- **Decision is at the instruction boundary only.** Devices tick per M-cycle and
  IF bits are set per M-cycle, but the CPU samples IE & IF once, when an
  instruction completes. This is how the hardware behaves, and Mooneye
  `intr_timing` depends on it.
- **Sampling order at the boundary [verify].** The working model is that the last
  M-cycle's devices tick first, then IE & IF is sampled, so an IF bit set in that
  M-cycle is seen at this boundary. Mooneye `intr_timing` and `ppu_intr_*` decide
  this. If they disagree, the order flips.
- **Dispatch micro-ops (5 M-cycles, no extra cycle for the PC set).** Matches SameBoy
  `GB_cpu_run` **[verify]**:
  1. `Read8(Pc)`: a real read, PC not incremented, result discarded.
  2. `Internal`.
  3. `Internal`.
  4. `PushHi`. The high write can land on IE ($FFFF) and cancel the request, so
     IE is sampled after this write **[verify]**.
  5. `PushLo`. IF is ANDed with that IE sample here. IF is taken after the low
     write, except when the low write lands on $FF0F: then the IF value from before
     the write is used (SameBoy `cycle_write_if`) **[verify]**. PC is set in this
     M-cycle. `Dispatch` then picks the vector (or $0000 if step 4 cancelled the
     request), clears the IF bit for the chosen source, and clears IME.
  Mooneye `acceptance/interrupts/ie_push` covers the re-sample and cancel case.
- **EI latch** (`cpu.rs:301-304`) stays at instruction start. IME takes effect at
  the M1 of the instruction after EI, and the poll happens at the boundary after
  that instruction completes.
- **EI then HALT: current bug (verified in code).** The EI latch is applied at the
  top of `tick`, so IME=1 when HALT runs. `exec` then sets `halt = true`
  (`cpu/exec.rs:22-24`). The post-instruction dispatch (`cpu.rs:391-394`)
  pushes HALT+1 (PC was already moved past HALT at `cpu.rs:376-378`) and jumps
  to the vector, but nothing clears `halt`. The only clear is the wake path
  (`cpu.rs:318`). So the CPU stays halted at the vector until IE & IF is
  non-zero again, and only then runs the handler.
  - The return address should be HALT, not HALT+1, so the handler returns to HALT
    and HALT runs again **[verify]**. This is a reading of the Pan Docs halt-bug
    section, and the Pan Docs wording is itself **[verify]**. SameBoy's behaviour
    here is also **[verify]**.
- **Phase 3 keeps this path** (the 5 M-cycle lump, per the decision below). Phase 4
  replaces it with the micro-op sequence above, clears `halt` on dispatch, and
  fixes the return address once verified.

## HALT and STOP

- **HALT** has no bus read at PC in the phase 1 table until it is checked. Whether
  SameBoy `halt()` performs a read there is **[verify]**.
- **HALT wake** likely costs one extra M-cycle before dispatch or fetch
  (SameBoy adds 4 T in its wake path, 2 or 4 depending on model and `just_halted`).
  **[verify]** against Mooneye `halt_ime1_timing2`, which currently fails and is
  the test that settles it.
- **EI then HALT** is described under Interrupts.
- **halt_bug** triggers when HALT executes with IME=0 and IE & IF ≠ 0 (Pan Docs,
  `cpu/exec.rs:21`). It does not depend on the wake path. The next fetch is
  `FetchOpcode { inc_pc: false }`.
- **STOP** is two bytes: $10 plus a padding byte. Phase 1 table shape (decided):
  `FetchOpcode` (M1, 1), `SampleIrq` (0), `CondSkip { cond: IrqClear, skip: 1 }`
  (0), `ReadImm8` into a discarded temp (the padding byte, 1 M-cycle), and
  `StopEffect` (0, folded into the M-cycle of the op before it: the padding read
  when nothing is pending, M1 when something is **[verify]**).
  - Ordering model (b), adopted **[verify]** against SameBoy `stop()`: IE & IF is
    checked first. If nothing is pending, the padding byte is read (1 M-cycle).
    If something is pending, the padding byte is not read and it executes next.
    `CondSkip` skips only the padding read; `StopEffect` still runs, in M1 on
    that path.
  - **Cost.** No interrupt pending: STOP costs 2 M-cycles (M1 fetch + 1 M-cycle
    padding read). Interrupt pending on entry: 1 M-cycle **[verify]**, replacing
    the earlier "1 or 2" range.
  - **[verify]** SameBoy `stop()` also checks JOYP, so a held button exits STOP
    immediately. The flat cost above does not model this (phase 4).
  - **[verify]** A CGB speed switch stalls about 2050 M-cycles per Pan Docs. The
    flat 2 M-cycle cost is therefore a simplification on that path (phase 4).
  - **Phase 3 delegates STOP to the legacy path.** In phase 3, `CPU::step` runs the
    STOP arm of `exec` (`cpu/exec.rs:38-54`) in one call and returns its count. Legacy
    STOP costs 1 M-cycle on both paths (`cpu/exec.rs:53`), reads $FFFF and $FF0F
    through `Bus::read` (`cpu/exec.rs:45`), and rewinds PC when an interrupt is
    pending. Phase 3 STOP behaviour and timing are therefore unchanged. The
    2 M-cycle no-interrupt cost first takes effect in phase 4.
  - **DIV reset** is new behaviour. `cpu/exec.rs:31` says it is not modelled. It
    lands with `StopEffect` in phase 4. Legacy STOP stays unchanged in phase 3, so
    the DIV reset does not change the phase 3 path. It is gated in phase 4 (see
    Phases and gates).

## Engine and host-facing decisions

- **Public API stays at instruction boundaries.** `tick_cycles` and
  `tick_to_vblank` keep their budget loop, but the loop only tests the budget
  when `cpu.at_boundary()` is true. Overshoot is still at most one instruction,
  so `wasm/src/lib.rs:93-101` and `core/tests/system_mode.rs:86-89` keep working.
- `Engine::step_instruction()` (new) for TUI and debugger. the TUI loop (since removed; see `play/src/bin/play.rs`)
  currently calls `tick_cycles(1)` and should move to it.
- **`trace_instructions`** (`engine/tick.rs:77-179`) loops "step until boundary".
  It never ticks devices today; it calls `cpu.tick` only (line 133). Phase 3 adds
  device ticking there, which is a behaviour change to the trace loop. The device
  ticks at `engine/tick.rs:224-225` are in `tick_to_vblank` (`tick.rs:194-249`),
  not here.
- **HDMA drain stays at instruction boundaries in phase 3.** Per-M-cycle draining
  would move HDMA mid-instruction and shift the budgets pinned in
  `core/tests/hdma.rs:189-198`. Revisit only as a separate step after phase 4.
  GDMA and OAM DMA stay instant with no CPU stall.
- **Save states:** `save_state(&self)` (`engine/save.rs:171`) only runs at a
  boundary, so it does not change. `CpuSaveState` (`cpu.rs:446-464`) already
  holds `ime_pending` and `halt_bug`. HALT and dispatch states stay at instruction
  boundaries, so `SAVE_STATE_VERSION` stays 1. Mid-instruction saves are a
  separate, later decision that needs a version bump.
- **PC during a multi-M-cycle instruction** is the hardware value. Consumers that
  disassemble from `cpu_regs().pc` need a boundary check: the debugger's disassembly (since removed),
  the MCP `step_until` (since replaced by `input`), `core/tests/mooneye.rs:49`.
- **Frame-boundary consumers** rely on `tick_to_vblank` ending at a frame edge:
  `wasm/src/lib.rs:115`, `mcp/src/main.rs` (frame loop around 107-109).

## Tests and tools affected

- `core/src/tests/video_atomicity.rs` assumes `tick_cycles(100)` never overshoots
  an instruction. Re-check its premise.
- `core/tests/hdma.rs:189-198` pins exact budgets. `core/tests/system_mode.rs:101-135`
  compares engines at fixed budgets. `core/tests/small_regs.rs:98,121` polls PCM at
  4 T steps.
- `core/src/cpu/tests.rs` (lines 52, 65, 73, 83) calls `tick` directly and needs a
  "run one instruction" helper.
- `core/tests/blargg_instr_timing.rs` measures per-instruction totals. It is in the
  phase 0 baseline (1 passing, `docs/history/micro-op-phase0-baseline.md`), so the full-suite
  gate covers it.
- The opcode table in `core/src/instr.rs` is the decode source. `core/src/tests/opcode_reference.rs`
  and `tools/opcodes.json` were deleted in 46f8d2d and are not an oracle. BIT b,(HL) is
  3 M-cycles, and the tables must be sourced independently.
- `mcp` tools and the play binary need a run after phase 3.

## Phases and gates

0. **Baseline. Partly done.** `docs/history/micro-op-phase0-baseline.md` at HEAD f4f252b: 222 passing,
   46 failing (34 Mooneye, 6 `oam_bug`, 3 + 3 mem_timing). Phase 0 is not complete:
   the wasm frame-time baseline is missing, and the phase 3 budget depends on it.
   There is no benchmark or frame-time harness in the repo (checked). Prerequisite
   task, before phase 3: add a timing script in `web/` that loads the wasm build
   (`npm run build:wasm`, `wasm-release` profile), runs `tick_to_vblank` for N frames
   of `core/tests/roms/dmg-acid2.gb`, and records the median ms per frame in
   `docs/history/micro-op-phase0-baseline.md`. The `--target web` output may need a
   non-browser loader; decide that when the script is written **[verify]**.
1. **Tables, no runtime change. Done** (`core/src/cpu/micro.rs`, `micro_expected.txt`). Both sources agree on every BASE body: gbctr and SameBoy, checked line by line. The gate test fails on a wrong entry, and the M-cycle counts match the legacy CPU except STOP (two M here, one legacy until phase 4). CB bodies follow the CB rule, checked against the legacy costs. Write `MicroOp` and the `BASE`/`CB` tables. Gate
   against hand-written per-opcode access traces (kind, address, M-cycle index),
   cross-checked against two independent sources (gbctr and SameBoy), not
   against `mem_timing2`, which only runs after phase 3. The table file cites each
   entry's source and its cost.
2. **Parallel executor. Done** (`core/src/cpu/step.rs`, oracle in `cpu/step_tests.rs`). `CPU::step` walks the tables, one M-cycle per table entry, and `commit` does the register and flag work with no bus access. The oracle checks 498 opcodes (CB and base, less HALT, STOP, the undefined opcodes and BASE 0xCB) at 24 random states each: same accesses, values and order as `tick` (with the IF/IE poll filtered), same M-cycle count, same registers, flags, PC, SP and WRAM, and each access in the M-cycle its expected trace gives. OAM DMA is kept out of the random operands rather than filtered. HALT, STOP and dispatch still run through `tick` until phase 3 and 4. Add `CPU::step` alongside `tick`. Oracle has two parts:
   - **Ordered bus-access sequence**: (kind, address, value) in order, compared
     against the legacy `tick` trace recorded by the same instrumented Bus. Legacy
     has no M-cycle index, so this part cannot check timing.
   - **M-cycle index**: compared against the phase 1 hand-written traces.
   Final-state comparison misses double writes and wrong positions, so it is not
   used.
   - The instrumented `Bus` (`core/src/bus.rs:26`) is a concrete struct rebuilt
     about 15 times, and `read` takes `&self`. The recorder is a `Cell`/`RefCell`
     sink behind a `cfg(test)` field.
   - Filtered out of the trace and tagged: OAM DMA and GDMA reads inside a CPU write
     (`bus.rs:190`, `bus.rs:235`), the HDMA drain's own Bus (`engine/tick.rs:51`,
     and its copy in `tick_to_vblank` at `engine/tick.rs:235`),
     and the $FF0F and $FFFF poll reads from `irq_pending` (`cpu/interrupts.rs:12`,
     called from `cpu.rs:391`). The poll reads are filtered like the DMA reads.
   - Cover all 256 base and 256 CB opcodes with randomized registers and memory,
     with IME=0 and IE=0 ($FFFF = 0) in every random case. Also `ime_pending`,
     `halt` and `halt_bug` are all false: the top of `tick` (`cpu.rs:301`)
     applies `ime_pending` and would set IME early, and a set `halt` or
     `halt_bug` changes the fetch path. With IME=0 the post-instruction check
     (`cpu.rs:391`) short-circuits and reads nothing, so the only poll reads
     come from RETI (`cpu/exec.rs:60-63`): it sets IME=1 before that check.
     Legacy RETI makes those two poll reads. The filter below drops them from
     both traces, so they are not compared. IE=0 means no dispatch follows.
     Random addresses stay out of $FF00-$FFFF (SP included) and MBC ranges. LDH
     variants target HRAM ($FF80-$FFFE). `LD (C),A` and `LD A,(C)` need C in
     $80-$FE, so $FF00+C lands in HRAM and never on $FF0F or $FFFF. SP starts in
     WRAM with a margin ($C010-$DFEF), so the push or pop of one instruction
     cannot wrap to $0000 or reach $FFxx.
   - Exclude HALT, STOP, and the undefined opcodes (`exec` treats them as a 1-M NOP,
     `cpu/exec.rs:14`). EI and DI stay in: with IME=0 they make no poll reads.
   - Gate: zero diffs on both parts.
3. **Switch the engine. Done.** `tick_cycles`, `tick_to_vblank` and `trace_instructions` now run instructions through `CPU::step_mcycle` (in `engine/tick.rs`), ticking APU, timer, serial and PPU after each M-cycle. Halt, the halt bug and dispatch still run through `tick`. Dispatch is checked after each instruction, as in `tick`, so EI keeps its delay. Results: no test that passed at baseline fails; 27 of the 36 baseline failures now pass, including all six `mem_timing` tests. Wasm frame time is 0.94 ms against 0.91 ms (+3%). Deviation: STOP runs through its table (two M-cycles, IE and IF read untraced), not the legacy arm (one M-cycle). The phase 4 STOP work covers that. Per-M-cycle device ticking in `tick_cycles`,
   `tick_to_vblank`, and `trace_instructions`. HALT and dispatch keep the legacy
   behaviour: a 1 M-cycle halt loop and the 5 M-cycle lump, with IE & IF polled at
   the boundary. STOP delegates to the legacy arm (see HALT and STOP). The HDMA
   drain stays at boundaries.
   - Gate: **no new failures versus the phase 0 baseline across the full suite**.
   - Gate: `mem_timing` and `mem_timing2` (0 of 3 passing each today) show fewer
     failures than the baseline.
   - Not a gate: the Mooneye instruction timing set (`call_timing`, `push_timing`,
     `ret_timing`, `jp_timing`, `rst_timing`, `ld_hl_sp_e_timing`, and others).
     Expected to stay red: these probe OAM DMA bus blocking, which stays instant
     (expectation, not yet measured). Cycle-accurate OAM DMA is a separate follow-up.
   - Gate: wasm frame time within a budget set from the baseline recorded in phase 0
     (the prerequisite above). Device tick calls roughly double, so the budget is the check.
     Threshold: no more than N% above the phase 0 baseline median, with N set when
     the baseline is recorded. Starting value N=25, to confirm.
4. **Interrupts and HALT as micro-ops. Done.** Dispatch is the five-M-cycle `DISPATCH` table: read PC, two idle M-cycles, push the high byte, re-sample IE, push the low byte with IF ANDed in, then set PC, clear the IF bit, and clear IME and HALT. A halt wake is one idle M-cycle, then dispatch (IME set) or a fetch (IME clear); Mooneye `halt_ime1_timing2` and `halt_ime0_nointr_timing` fix that cost. EI then HALT with a request pending pushes HALT itself (SameBoy `halt()`; an Opus check agreed), so the handler returns to HALT. The halt bug is a fetch that leaves PC in place. STOP's DIV reset and speed switch are skipped when a selected button line is low (SameBoy `stop()`). Results: `di_timing` and `halt_ime1_timing2` now pass; every listed interrupt and HALT gate passes. Still open: the speed-switch stall length (unresolved against SameBoy's countdown), the `ie_push` ROM (not vendored), and the JOYP exit has no test yet. Replace the legacy HALT and dispatch with
   the micro-ops above, fix EI then HALT, and move STOP's DIV reset in with
   `StopEffect`. STOP moves to the two-path table shape (see HALT and STOP).
   The JOYP exit and the CGB speed-switch stall (both [verify], see HALT and STOP)
   are decided here.
   - Prerequisite task: get the Blargg `interrupt_time` and `halt_bug` ROMs reporting.
     `core/tests/roms/blargg/UNWIRED.md` says neither produces serial output, and
     suspects a harness or startup fault. `interrupt_time` may also need its budget
     raised (`ROM_BUDGET_CHUNKS`). They are not gates until they report.
   - Gates, all existing: Mooneye `intr_timing`, `reti_intr_timing`, `halt_ime0_*`,
     `halt_ime1_timing`, `ei_*` (these pass today), `halt_ime1_timing2` and
     `di_timing` (these fail today and are the targets), plus the unit tests in
     `core/src/tests/cpu_interrupts.rs`.
   - Gates to add: vendor Mooneye `acceptance/interrupts/ie_push`; a new unit test
     for EI then HALT with a pending interrupt; a new unit test for STOP's DIV
     reset; and the Blargg `interrupt_time` and `halt_bug` ROMs, once they report.
   - Plus the phase 3 gate.
5. **Remove `tick`. Partly done.** The legacy path (`tick`, `exec`, `flow`, the bus-taking register helpers and `service_interrupt`) is compiled for tests only. Nothing in the engine, the wasm build or the MCP build calls it. It stays as the oracle reference, since the oracle checks each access against it. The code can be deleted once the oracle compares against the expected traces alone, which needs a resolver for symbolic addresses and values. That resolver is not written yet. Update `docs/history/roadmap.md`. Cite each table entry's timing
   source (Pan Docs, gbctr, SameBoy, Mooneye) in the table file.

## Risks

- EI, HALT, and halt_bug timing regressions (phase 4 is the hard part).
- Interrupt re-sample during the high push (`ie_push`) is easy to get wrong.
- Boundary sampling order (Interrupts) is unverified and decides `intr_timing` and
  `ppu_intr_*`.
- Performance: more calls per instruction on wasm.
- DMA and HDMA reading through the same bus while the CPU is mid-instruction.
- Double speed: PPU and APU get half the T per M-cycle, which the timer does not.
- OAM DMA stays instant, so Mooneye timing tests that need its bus blocking stay red.
- Save-state compatibility: boundary-only saves avoid it for now.
- Unverified sources: gbctr's dispatch and HALT diagrams were not fetched, so the
  overlapped-fetch numbering is inferred from SameBoy. Reading the gbctr PDF
  would settle it.
- Follow-up (not in this plan's edits): the comment at `cpu/exec.rs:28-37` still
  calls STOP 1 byte, which is stale against the two-byte decision. Fix the
  comment in a code change, not here.

## Decisions (resolved)

- **Phase 0 baseline recorded, but phase 0 is not complete.** Baseline in
  `docs/history/micro-op-phase0-baseline.md`: 222 passing, 46 failing (re-recorded in the core audit). The wasm frame-time
  baseline is still missing and must be recorded before phase 3.
- **BIT b,(HL)** is 3 M-cycles (12 T).
- **STOP** is two bytes. No interrupt pending: STOP costs 2 M-cycles (M1 fetch +
  1 M-cycle padding read) (decided, unchanged). With an interrupt pending on entry
  the padding is not read, so the cost is 1 M-cycle **[verify]** (changed in v5, not
  "1 or 2"). Phase 3 keeps the legacy 1 M-cycle STOP (see HALT and STOP).
- **Phase 3 keeps the legacy HALT and dispatch** (decided). Phase 4 replaces them.
- **HDMA** drains at instruction boundaries through phase 3 (chosen, so pinned
  budgets hold).
- **Save states** are boundary-only in phase 3. The core audit bumped the version to 4, so the format changed and the save files from before it no longer load. Before that the format and version 1 stayed as
  they are, so existing saves keep loading.
- **Rollout** uses a parallel `CPU::step` path (phases 2 and 3), not a cargo feature.
- **Status:** v6 revision done. Phase 1 (tables, no runtime change) is next; not started.

## Review log

- B1 (oracle): fixed. Phase 2 compares (kind, address, value) against legacy `tick` and the M-cycle index against phase 1 traces.
- B2 (Commit with operands): fixed. `Commit` is operand-free and re-decodes at run time.
- S1 (cost bullet): fixed. Push/Pop split into one-cycle ops; M-cycle index is the running cost total.
- S2 (trace_instructions citation): verified against repo. Cited as `tick.rs:77-179` (closing brace at line 179, not 182). Device ticks at 224-225 are in `tick_to_vblank`. Phase 3 device ticking in `trace_instructions` is stated as a behaviour change. Serial added to the device bullet.
- S3 (EI then HALT): verified in code. Bug described as halt staying set after dispatch. Phase 4 fix stated. Return address marked [verify].
- S4 (STOP): fixed. Read-then-rewind is one of two [verify] models. 2 M-cycle decision kept. `exec.rs:31` confirmed (DIV reset not modelled). DIV reset gated in phase 4.
- S5 (dispatch step 5): fixed. Vector choice uses IF read before the low write, marked [verify].
- S6 (interrupt_time, halt_bug): verified against `UNWIRED.md`. Made a phase 4 prerequisite, not gates.
- S7 (phase 3 gate): fixed. Gate on `mem_timing`/`mem_timing2`. Mooneye timing set moved out of the gate and marked [verify]. OAM DMA listed as follow-up.
- S8 (blargg_instr_timing): verified in baseline (1 passing). Out-of-date sentence deleted.
- S9 (sample order): fixed. Order pinned as working model, marked [verify], with the tests that decide it.
- S10 (FetchCb): fixed. Comment now says M2.
- Extra: dispatch step 4 said IE is re-sampled "once the low write has landed", which contradicts step 5. Reworded to re-sample after the high write, marked [verify].
- Kept as confirmed: test counts 222/46 at f4f252b, Mooneye test names, dispatch order, BIT b,(HL) = 3 M-cycles.

### Round 2 (v4 to v5)

- SF1 (cost list): fixed. Every variant has a fixed cost. AluTemp is always 0 (`INC (HL)` is fetch, read, write). Dispatch and StopEffect are placed in named M-cycles.
- SF2 (STOP): fixed [verify]. Model (b) adopted. `Cond::IrqClear` is fed by SampleIrq. Phase 3 delegates STOP to legacy `exec.rs:38-54`. Pending-path cost changed to 1 M-cycle, recorded in Decisions. Legacy costs 1 M-cycle on both paths (`exec.rs:53`), noted.
- SF3 (phase 2 oracle): fixed. Random cases use IME=0 and IE=0. RETI keeps its poll (`mod.rs:391` runs after RETI sets IME). FF0F and FFFF poll reads are tagged filtered. Verified: with IME=0, no non-HALT/STOP/RETI instruction reads them.
- SF4 (frame-time gate): fixed. No benchmark or harness exists in the repo (checked). Prerequisite added to phase 0. Phase 0 marked not complete.
- SF5 (dispatch step 5): fixed [verify]. IE sampled after the high write. IF ANDed at step 5, with the pre-write value when the low write lands on $FF0F.
- SF6 (citation): verified. The post-instruction dispatch is at `cpu.rs:391-394` (comment 382-390). The old `383-386` was the only occurrence, now fixed.
- SF7 (oracle path): fixed. The file is `core/src/tests/opcode_reference.rs`. `tools/opcodes.json` is correct as cited: it was deleted in 46f8d2d (checked in the commit stat). `docs/history/roadmap.md` and `docs/repo-reorg-plan.md` also cite the old path but are outside this edit.
- SF8 (EI then HALT): fixed [verify]. Return address stated as HALT, with Pan Docs marked [verify]. The claims that SameBoy `halt()` does `pc--` and does a real read are removed from the text and marked [verify]. HALT read kept out of phase 1.

### Round 3 (v5 to v6)

- 1 (STOP decision bullet): fixed. "Real 2 M-cycle read" replaced with the no-interrupt cost (M1 fetch + 1 M-cycle padding read), matching the STOP section.
- 2 (StopEffect placement): fixed. Under the "folded into the op before it" rule: padding read when nothing is pending, M1 when something is. Stated in the cost list and the STOP section.
- a (bus.rs:26): checked, not changed. `pub(crate) struct Bus` is at `bus.rs:26`; lines 22-25 are its doc comment, so the citation was already right.
- b (HDMA drain): fixed. `engine/tick.rs:235` (the `tick_to_vblank` copy) added next to `tick.rs:51` in the phase 2 filter list.
- c (phase 2 start state): fixed. `ime_pending`, `halt` and `halt_bug` must be false (top of `tick`, `cpu.rs:301`).
- d (phase 2 addresses): fixed. `$FF00+C` needs C in $80-$FE; SP starts in WRAM with a $C010-$DFEF margin.
- e (RETI wording): fixed. Legacy RETI makes the two poll reads, and the filter drops them from both traces.
- f (frame-time gate): fixed. Threshold N=25% above the phase 0 baseline median, set when the baseline is recorded; marked as a starting value to confirm.
- g (JOYP and speed switch): fixed. Two [verify] notes added to the STOP section, cross-referenced to phase 4.
- h (Mooneye timing set): fixed. Stated as an expected failure (OAM DMA stays instant), marked as an expectation, not measured.
- i (stale comment): fixed as a follow-up under Risks. The comment starts at `cpu/exec.rs:28`, not 27, so the range is 28-37. Code not edited.

## OAM DMA (after phase 5)

OAM DMA is no longer instant. A write to $FF46 starts a transfer that copies one
byte per M-cycle, starting two M-cycles after the write, so it takes 162 M-cycles.
While it runs, CPU accesses follow the bus rule (Pan Docs "OAM DMA bus
conflicts"): OAM reads give $FF, I/O and HRAM are always reachable, and on the
same external or video bus as the transfer's source the CPU reads the byte being
copied. On the other bus it reads normally. $FF46 stays writable, so a write
restarts the transfer. The two-M-cycle delay is the value that makes Mooneye
oam_dma_timing and the instruction-timing ROMs pass. Save states carry the
transfer's progress (save version 6).

## Verification log (core audit)

Checked against SameBoy's `sm83_cpu.c` and `timing.c` (MIT, not vendored) and
gbctr. Local copies were used for the check; they are not in the repo.

- **Dispatch order.** Confirmed. Read PC, then an internal cycle, then the high
  push, then IE is re-sampled, then the low push with IF ANDed in. The vector is
  chosen after that, and the IF bit is cleared then. Matches the Interrupts section.
- **Boundary sampling.** Confirmed. `GB_cpu_run` computes `IE & IF` at the start of
  the boundary, after syncing the devices. An IF bit raised in the last M-cycle of
  the previous instruction is seen at that boundary. Matches the working model.
- **EI then HALT.** Confirmed. In `halt()`, with IME set and an interrupt pending,
  SameBoy does `pc--`. The dispatch then pushes HALT itself, so the handler returns
  to HALT. The plan's HALT+1 is wrong, and the phase 4 fix should push HALT.
- **HALT bug.** Confirmed. IME clear and `IE & IF != 0` at HALT sets `halt_bug`.
- **STOP padding byte.** Confirmed model (b). The padding byte is read only when no
  interrupt is pending.
- **STOP and JOYP.** Confirmed. A selected JOYP line low exits STOP at once, with no
  DIV reset and no padding read. Our code does reset DIV on this path, so phase 4
  must skip the reset when `exit_by_joyp` is set.
- **STOP resets DIV.** Confirmed for the non-JOYP path (`enter_stop_mode` writes DIV).
- **Speed-switch stall.** Still open. SameBoy sets `speed_switch_halt_countdown` to
  0x20008 in `timing.c`, but the unit is not clear from the source alone, and Pan
  Docs' ~2050 M-cycles does not obviously match it. Settle it against a test ROM
  before implementing.
- **Blargg `interrupt_time` and `halt_bug`.** Both report on screen and pass. They
  are now wired as golden-screen tests in `core/tests/blargg_screen.rs`, so they
  are no longer blockers for phase 4.
