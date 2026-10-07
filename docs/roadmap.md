# spelpojk roadmap — remaining work

Status: DMG core complete and tested (CPU, timer, serial, APU timing
model, interrupts + HALT bug, joypad, background + window rendering).
Tetris boots to menus with correct graphics. Everything below is
ordered roughly by build sequence.

## Done (context only)

- [x] CPU (SM83 incl. flags, `Undefined`, assembler + round-trip pin)
- [x] Timer (DIV/TIMA/TMA/TAC, timer interrupt)
- [x] Serial port output capture (SB/SC)
- [x] APU timing model — 12/12 `dmg_sound`
- [x] Interrupt dispatch + HALT bug + EI timing (+20 T service cost)
- [x] Joypad ($FF00 matrix, interrupt, host API) + tests
- [x] PPU background + window + BGR555 framebuffer + screenshot tooling
- [x] Cartridge header parsing (synthetic tests), Mapper None/MBC1 basics
- [x] Flat Bus architecture; Blargg suites green (except `mem_timing`)

## Stage 1 — sprites (PPU completion, DMG)

- [ ] OAM scan: pick up to 10 sprites per scanline, OAM order
- [ ] 8x8 / 8x16 tile fetch (LCDC.2), X/Y flip
- [ ] Palettes OBP0/OBP1, per-sprite palette select
- [ ] Priority: BG-over-sprite flag, X-position tiebreak, sprite-sprite order
- [ ] Sprite/background pixel mixing into the scanline
- [ ] Tests: synthetic sprite ROMs (positions, flip, priority cases);
      `dmg-acid2` (MIT) as gold-standard acceptance later
- [ ] Acceptance: Tetris gameplay pieces render

## Stage 2 — PPU correctness (STAT, blocking, DMA)

- [ ] Real STAT mode state machine on the dot counter (modes 2/3/0)
- [ ] LYC compare + STAT mode interrupts through the dispatch
- [ ] VRAM/OAM access blocking during modes 2/3
- [ ] OAM DMA (`$FF46`): 160-byte transfer + timing + restart behavior
- [ ] Tests: mooneye `oam_dma*` (MIT), Blargg `oam_bug`; `mem_timing` +
      `mem_timing-2` go green (needs access-phase timing)
- [ ] Vendor: Blargg `oam_bug`, `mem_timing-2` (same no-license posture
      as kept ROMs, with attribution)

## Stage 3 — cartridge breadth (boot real games)

- [ ] MBC3: banking, RAM enable, RTC latch + wall clock
      (needs the wall-clock decision: tiny `Clock` trait vs timestamps)
- [ ] MBC5: banking, RAM enable/banking (+ rumble output hook)
- [ ] MBC1 gaps: RAM-enable gating, RAM banking mode
- [ ] Battery persistence (file-backed cart RAM)
- [ ] Tests: synthetic ROM-image bank-switch tests (no fixtures);
      Tetris still boots (no regressions)

## Stage 4 — audio synthesis + frontend

- [ ] APU output stage: DAC mixing, noise LFSR stepping, sample buffer
- [ ] Structural tests (zero-crossing frequency, envelope slope,
      deterministic LFSR sequence, wave playback) — no reference audio
- [ ] Frontend decision (still open): native (winit/pixels + audio)
      vs web — drives framebuffer presentation + audio drain + input map
- [ ] Frame pacing, save states

## Stage 5 — accuracy backlog

- [ ] Timer edges: TAC-disable glitches, TIMA write-near-overflow
      (Blargg `interrupt_time`, mooneye `div_timing` as arbiters)
- [ ] `EI;HALT` micro-edge (documented limitation in `cpu.rs`)
- [ ] LCD-disable behavior (LY freeze vs free-run)
- [ ] STOP semantics beyond the DMG stub

## Stage 6 — CGB (deferred by decision, do not start early)

- [ ] Mode switch (header flag), VRAM/WRAM banking, 16 palettes + regs
- [ ] Double-speed + tick-unit refactor, `KEY1`/`STOP` handshake
- [ ] HDMA (general + HBlank), PCM regs (`$FF76/77`), CGB APU quirks
- [ ] Acceptance: `cgb-acid2` (MIT), Blargg `cgb_sound` (no-license
      posture); PCM unlocks SameSuite
- [ ] Guardrails until then: BGR555 framebuffer, additive VRAM/WRAM
      sizing, palette mapping in one place (all already in place)

## Explicitly out of scope unless revisited

- Boot ROM execution (we boot post-boot at `$0100`)
- SGB support
- Link-cable multiplayer
