# Repo reorganization: draft plan

Status: draft, not started. Nothing here is implemented.

## Current state (as found)

- Root `Cargo.toml` is both the `spelpojk` package (the core) and the workspace
  root, with members `desktop`, `wasm`, `mcp-gamebot`. The `wasm-debug` profile
  and the workspace lint table live in the same file.
- All three hosts depend on the core via `spelpojk = { path = ".." }`.
- `src/cartridge.rs` is the module-file style we want more of: it declares
  `features`, `header`, `mapper`, and `src/cartridge/mapper.rs` declares
  `mbc1`/`mbc3`/`mbc5`/`none`. Everything else in `src/` is flat.
- Public surface (`src/lib.rs`) exposes `pub mod instr` and `pub mod save_state`,
  plus re-exports of `CpuRegs`, `MapperState`, `SaveState`, `Button`, `DMG_GRAY`,
  `Framebuffer`, and others.
- Save-state types are spread across files. `Mbc1SaveState`, `Mbc3SaveState`,
  `Mbc5SaveState`, and `MapperSaveState` live in `src/cartridge/mapper.rs`, while
  the mapper impls in `mapper/*.rs` refer to them as `super::...`. CPU and device
  state live in `src/save_state.rs` (`CpuSaveState` at lines 33-50, etc.).
- `tests/` at the root holds 21 integration suites plus `tests/roms/` (vendored
  Blargg and Mooneye ROMs, the bulk of the repo's file count).
- The root test suites use only public paths, mostly `Engine`, `EngineOptions`,
  `SystemMode`, `Button`, `SaveState`, and `instr::{Instruction, Reg, Alu, Cond}`.
  `instr` is public only because the decode-table tests need it.
- `mcp-gamebot/` is the MCP server (`spelpojk-mcp`, binary `gamebot`).

## Goals, as stated

1. Restructure `src/` into module directories, following `cartridge/`.
2. Keep each type's save-state form next to the type it saves. Mapper state
   types live with the mapper.
3. Move the core into a `core/` package. No root-level package.
4. Rename `mcp-gamebot` to `mcp`.
5. Reduce implementation surface exposed to integration tests.

## Proposed layout

```
Cargo.toml              virtual workspace: members, shared lints, wasm-debug profile
rust-toolchain.toml     stays
rustfmt.toml            stays
core/                   package "spelpojk" (lib name unchanged)
  Cargo.toml
  src/
    lib.rs              public API only
    engine.rs           Engine, EngineOptions, tick loops (today's lib.rs body)
    bus.rs
    memory.rs
    time.rs
    cpu.rs              + cpu/instr.rs, cpu/exec.rs, cpu/interrupts.rs
    ppu.rs              + ppu/ (sprites, fetch, palettes) as it grows
    apu.rs              + apu/ (channels)
    timer.rs
    joypad.rs
    serial.rs
    cartridge.rs        already the pattern
    cartridge/mapper.rs + mapper/{mbc1,mbc3,mbc5,none}.rs, each with its save-state struct
    cartridge/header.rs, features.rs
    save_state.rs       envelope (magic, version, length) and top-level composition only
  tests/                integration suites, public API only
    roms/               vendored ROMs (or moved to a top-level test-roms/, see below)
desktop/                unchanged, path dep "../core"
wasm/                   unchanged, path dep "../core"
mcp/                    renamed from mcp-gamebot
web/                    unchanged; build scripts updated for new paths
```

### Save-state placement

Rule: each struct that carries state owns its save-state form, and its serde
derives sit in its own module. `save_state.rs` keeps only the envelope and the
composition of each device's state.

- `MapperSaveState` (the enum) stays in `cartridge/mapper.rs`, because the
  `Mapper` trait returns it. Each variant struct moves to its mapper file:
  `Mbc1SaveState` into `mbc1.rs`, and so on.
- `CpuSaveState` moves into `cpu.rs`, and each other device (timer, ppu, apu,
  joypad, serial, mem) follows the same pattern.
- The envelope and `SaveState::load_from_bytes` stay in `save_state.rs`.

This fits the earlier decision that serde derives live in the defining module so
private fields stay private.

### Public surface

Today's public API should be `Engine`, `EngineOptions`, `SystemMode`, `Button`,
`SaveState`, `Framebuffer`, `DMG_GRAY`, `RealTimeClock`, and `FrozenClock`. Each
item below needs a decision:

- `pub mod instr`: remove from the public API. Expose `Instruction` and friends
  only if a host needs them. The debugger in `desktop/src/dbg.rs` may. Check
  that first.
- `pub mod save_state`: keep only `SaveState` and its error type public.
- `CpuRegs`, `MapperState`: check whether hosts need them, or whether they are
  debugging hooks that belong behind a `debug` feature.
- Integration tests that need internals move to unit tests inside `core`
  (`src/cpu/tests.rs`, and so on). `tests/opcode_reference.rs` and
  `tests/flags`-style checks are the main candidates, since they test decode and
  flag tables. This is what lets `instr` become private.
- Hardware-ROM suites (`blargg_*`, `mooneye`, `acid2`) stay as integration tests,
  since they already use only `Engine`.

An alternative, if some internals must stay reachable from hosts or tests: a
`#[cfg(feature = "debug-api")]` module, off by default.

## Workspace and crate decisions

- Root `Cargo.toml` becomes a virtual manifest (`[workspace]` only). Cargo
  ignores `[profile.*]` and `[lints]` in non-root manifests, so
  `profile.wasm-debug` and `[workspace.lints]` move up to the root. Each member
  then uses `lints.workspace = true`, as it does today.
- The core crate keeps its lib name `spelpojk`, so `use spelpojk::...` in hosts
  and tests does not change. Only the path dependencies change, to `../core`.
- The `[lib] doctest = false` setting moves with the core.
- Package names: keep `spelpojk` (core), `spelpojk-desktop`, `spelpojk-wasm`.
  Rename `spelpojk-mcp` to `spelpojk-mcp` (unchanged) and decide the binary name
  (see questions).

## Things that point at paths and will need updating

- `web/` build scripts that reference `web/src/wasm` and the wasm build paths.
- `.gitignore` entries for `web/src/wasm`, build outputs, and any `target/`
  paths.
- `.vscode/` settings.
- `docs/roadmap.md`, `docs/cgb-plan.md`, `docs/dwarf-debugging.md`, and
  `docs/micro-op-cpu-plan.md`, which cite `src/cpu.rs:...` line numbers.
- `wasm-debug` profile comments that mention `web`'s `build:wasm:debug` script.
- Any MCP client configuration outside the repo that launches the `gamebot`
  binary by path (not found in this repo; check the user's config).

## Sequencing

1. **Wait for the other agent to finish editing.** The reorg moves almost every
   file in `src/`, so any concurrent edit becomes a conflict.
2. **Do the reorg before the micro-op CPU work** (see
   `docs/micro-op-cpu-plan.md`). That plan rewrites `cpu.rs`. Moving `cpu.rs` into
   `cpu/` afterwards would conflict with it. Doing the moves first also means
   the micro-op plan's file references get updated once, not twice.
3. Mechanical moves first, each as a `git mv` in its own commit, with no logic
   changes:
   a. Root workspace split: create `core/`, move `src/`, `tests/`, the core
      `Cargo.toml`, and update host path deps. Gate: `cargo test` green in each
      member, `cargo build` for wasm.
   b. Rename `mcp-gamebot` to `mcp`. Gate: `cargo build -p spelpojk-mcp`.
   c. Save-state moves: one device per commit. Gate: save-state round-trip
      tests, and `cargo test` per commit.
   d. Module directories (`cpu/`, `ppu/`, `apu/`, `engine.rs`): one per commit.
   e. Public-surface narrowing, after the tests that depend on internals are
      moved to unit tests. Gate: all hosts build.
4. Update the path references listed above in the same commit that moves each
   file, so history stays bisectable.

## Verification gates (every commit)

- `cargo test` for the workspace, using the phase 0 baseline from the micro-op
  plan. No new failures.
- `cargo build` for `desktop`, `wasm` (both release and `wasm-debug`), and `mcp`.
- The web build (`web/`) still produces a loadable wasm.

## Open questions for the owner

1. **Workspace shape.** Virtual root manifest (recommended; the usual Rust
   layout), or no root manifest at all with each crate built on its own?
2. **"MCP".** Is `mcp-gamebot` the server you mean? Should the binary also be
   renamed from `gamebot` to `mcp`, or keep `gamebot` as the command name and
   rename only the directory and package?
3. **Test ROMs.** Keep vendored ROMs under `core/tests/roms/` (suites stay next
   to the code), or move them to a top-level `test-roms/` shared by all suites?
4. **Narrowing the surface.** Should `instr`, `CpuRegs`, and `MapperState` be
   removed from the public API outright, or gated behind a `debug-api` feature
   that the desktop debugger enables?
