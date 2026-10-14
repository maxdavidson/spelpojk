# Core audit: fix plan

Follow-up to the swarm audit of `core/` (CPU, engine/timer, bus, PPU, APU,
mappers, peripherals and saves). Each step below is one issue, worked in order.
Each step is gated on the workspace suite: no test that passed at baseline may
fail. The baseline is HEAD f4f252b: 268 tests, 46 failing (34 Mooneye, 6
`oam_bug`, 3 `mem_timing`, 3 `mem_timing2`). Newly passing tests are recorded in
the step's notes.

Steps that change `SaveState` bump `SAVE_STATE_VERSION` by one. Save files from
before the bump no longer load.

## Steps

1. **Re-record the baseline.** `docs/history/micro-op-phase0-baseline.md` cites a commit
   that is not in the repo, and its counts do not match the suite. Re-record it
   at HEAD. The wasm frame-time baseline is still missing; that needs a browser
   or node harness, so it is out of scope here.
2. **Stale docs and comments.** Fix the comments the audit found wrong, after
   checking each against the code. No behaviour change.
3. **HALT-bug phantom reads** (`cpu.rs:330-337`). The bugged fetch reads an
   operand byte the instruction never uses. Adds a test-only read log to `Bus`,
   which is the phase 1 harness the plan calls for.
4. **Post-boot register values.** P1 reads `$CF` after boot, not `$FF`. SC unused
   bits read 1 (`$7E` DMG, `$7C` CGB).
5. **Timer.** TIMA is driven by a falling edge of the selected bit of DIV's
   internal counter. A DIV write or a TAC change can tick TIMA. Overflow reloads
   one M-cycle late, and TIMA/TMA writes in that window follow the hardware rules.
   Targets: `div_write`, `tim00`, `tim01_div_trigger`, `tim10`,
   `tim10_div_trigger`, `tim11`, `tima_reload`, `tima_write_reloading`,
   `tma_write_reloading`. Changes the timer state, so it bumps the save version.
6. **OAM DMA readback.** `$FF46` reads `$FF` today, and `tests/oam_dma.rs` pins
   that. Test whether it should read back the last written value, against
   `oam_dma_reg_read`. The 160-cycle duration stays for the refactor.
7. **Mappers.** MBC2 is not implemented, so `Engine::new` panics on MBC2 carts.
   Also: out-of-range ROM banks mirror instead of reading `$FF` (MBC3, MBC5),
   RAM banks mirror on MBC1/MBC3, the RTC carry bit can be cleared, RTC S/M/H
   registers keep their width, and MBC1/MBC5 get the `check_state` override.
8. **Save states.** Serialise the in-flight serial transfer and the PPU back
   buffer. Store a ROM identity and reject a mapper mismatch instead of dropping
   it silently. Add continuation tests: a save taken mid-frame and mid-transfer
   must resume identically to an uninterrupted run. Bumps the save version.

## Deferred to the micro-op refactor

These need the per-M-cycle engine, so fixing them now would be throwaway work.
Each is tracked in `docs/history/micro-op-cpu-plan.md`.

- Bus borrow: devices cannot tick between accesses, and the PPU is not on the bus.
- IF sampling at the instruction boundary (the plan's `[verify]` item).
- APU wave-RAM and retrigger constants, calibrated to instruction-start time
  (`channel.rs:62`, `:177`, `:210`).
- PPU: registers and OAM latch at line end, and VRAM/OAM mode gating is absent.
- OAM DMA duration and CPU lockout (160 M-cycles, HRAM only).
- STOP: DIV reset, the JOYP exit, and the CGB speed-switch stall. Each needs a
  verified reference first.

## Status

Gate result at the end: 304 tests, 36 failing, no test that passed at baseline
now fails. Ten baseline failures now pass: `div_write`, `tim00`, `tim01_div_trigger`,
`tim10`, `tim10_div_trigger`, `tim11`, `tima_reload`, `tima_write_reloading`,
`tma_write_reloading`, `oam_dma_reg_read`. Not yet committed.

| Step | Status | Notes |
|---|---|---|
| 1. Baseline | done | Re-recorded at f4f252b in `docs/history/micro-op-phase0-baseline.md`. Wasm frame-time baseline still missing. |
| 2. Docs | done | STOP, APU, time, PPU, MBC3, Mooneye and Blargg header comments corrected. |
| 3. HALT bug | done | Bus read log (test only) added. Four `halt_bug` tests. Phantom reads removed. |
| 4. Post-boot | done | P1 powers up at $CF (DMG value). SC powers up at $7E DMG, $7F CGB. The CGB value is from memory, not checked. |
| 5. Timer | done | Falling-edge model, DIV and TAC write edges, one-M-cycle reload window, STOP resets DIV. DMG DIV starts at $AB. Save version 2. |
| 6. OAM DMA readback | done | `$FF46` reads back the last write (Mooneye `oam_dma/reg_read`). Pinned test in `core/tests/oam_dma.rs` updated. |
| 7. Mappers | done | MBC2 implemented. ROM banks mirror (MBC3, MBC5). RAM banks mirror (MBC1, MBC3). RTC carry clears. RTC widths. Save version 3. |
| 8. Save states | done | PPU back buffer and serial in-flight transfer saved. ROM identity (global checksum) and mapper kind checked. `check_state` on MBC1, MBC2, MBC5. Continuation tests. Save version 4. |

Save files from before version 4 no longer load. The MCP session states in
`roms-local/` are affected.

## Deferred

Not done in this pass. Each needs the per-M-cycle engine or a reference first.

- PPU: LCD-off keeps the last picture (hardware shows blank). LY 153 quirk. CGB
  palette RAM not locked in mode 3. CGB OPRI `$FF6C` reads $FF and is ignored by sprite
  priority. VRAM/OAM mode gating. Register and OAM latching at line end.
- OAM DMA: 160-cycle duration and CPU lockout. OAM corruption bug not implemented.
- HDMA and GDMA cost no time; HBlank HDMA does not stall the CPU.
- APU: wave-RAM and retrigger constants (`channel.rs:62`, `:177`, `:210`). Envelope
  period 0 comment. Noise shifts 14 and 15. Zombie-mode envelope writes.
- Serial: transfer not aligned to the internal divider (up to 512 T).
- Mappers: MBC1M wiring (no vendored ROM uses it). RAM code `0x01` is rejected.
  Latch writes do not bump `battery_writes`. `header()` reparses per call.
- Debug: `trace_instructions` ticks no devices, so a HALT waiting for VBlank reports
  a false stall.
- Verify before changing: STOP wakes on JOYP. The speed-switch stall. The CGB post-boot
  values of P1 and SC.
