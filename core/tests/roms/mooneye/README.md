# Mooneye Test Suite — licence, provenance and how to run it

GPLv3+. Copyright (C) 2014-2020 Joonas Javanainen
<joonas.javanainen@gmail.com>. See the `LICENSE` file in the upstream
repository: https://github.com/Gekkio/mooneye-test-suite

## The ROMs are not vendored in this repository

The suite is copyleft, unlike the Blargg set in `../blargg/` (which states
no licence at all), so its binaries are not redistributed here. The tests
in `tests/mooneye.rs` read the ROMs at runtime from a gitignored directory
and **skip themselves when it is absent** — `cargo test` stays green on a
fresh clone.

To run them, place the acceptance tests under:

    core/tests/roms-local/mooneye/acceptance/...

The layout the tests expect is the upstream `acceptance/` tree. Get the
binaries from either:

- the official release `mts-20240926-1737-443f6e1`
  (https://gekkio.fi/files/mooneye-test-suite/) — upstream ships sources
  only (built with `wla-dx`), so the release binaries are the authoritative
  build; or
- a third-party mirror of a built tree, e.g.
  `yusenthebot/gameboy-emu` at `roms/mooneye/acceptance/` (not
  byte-identical to the official release).

What this project checks against: every DMG ABC acceptance test in the
official release. The boot tests for the other models (dmg0, MGB, SGB,
SGB2) and the `emulator-only/` (MBC banking) and `manual-only/` suites are
not covered by `mooneye.rs`; the MBC concern is tested separately.

## How the suite reports

Not text. A test loads its result into B, C, D, E, H and L and executes
`ld b,b` (opcode `$40`) — a no-op real code never emits — then halts. The
signature is Fibonacci on success (3, 5, 8, 13, 21, 34) and `$42` in every
register on failure.

The core counts breakpoints and stops there; it does not interpret the
registers. See `Engine::debug_magic_breakpoints`.
