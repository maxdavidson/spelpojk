# Blargg Game Boy test ROMs — provenance and license note

These are Shay Green's (Blargg) Game Boy hardware test ROMs, used by this
project's test suite (`tests/blargg_*.rs`) to validate CPU, timing, and
APU emulation against real hardware behavior:

- `cpu_instrs_individual/` — CPU instruction behavior (11 singles)
- `dmg_sound_singles/` — DMG sound hardware (12 singles)
- `cgb_sound_singles/` — CGB sound hardware (12 singles, same author/suite,
  CGB-required header)
- `instr_timing.gb` — instruction timing
- `mem_timing_singles/` — memory access timing (3 singles; the first
  series, which times out rather than reporting)
- `mem_timing2_singles/` — memory access timing (3 singles; the second
  series, which reports a per-instruction failure list — the sharper of
  the two)
- `oam_bug_singles/` — OAM corruption bug (8 singles; DMG-only behaviour,
  run in DMG mode)
- `halt_bug.gb` — HALT bug (vendored, not wired: see below)
- `interrupt_time.gb` — interrupt dispatch timing (vendored, not wired)

Not wired: `halt_bug.gb` and `interrupt_time.gb` produce no serial
transfers and no cart-RAM report against this engine, so a run burns the
full cycle ceiling without a verdict. They are kept vendored so the gap is
explicit rather than someone re-fetching them and starting over. Raising
the serial interrupt on transfer completion did not unblock either — they
never reach a transfer.

## Provenance

Originally published by the author for engine testing (2008-2013) at
http://blargg.parodius.com/gb-tests/ (dead) and later
http://blargg.8bitalley.com/parodius/gb-tests/ (dead). Mirrored at
https://gbdev.gg8.se/files/roms/blargg-gb-tests/ and by community repos
(e.g. retrio/gb-test-roms, crzysdrs/blarggs-test-roms, L-P/blargg-test-roms).
Source code for most tests is published alongside the binaries upstream.

## License status (honest version)

No license is stated anywhere — not in the ROMs, not in the author's
`readme.txt`, not in any mirror we checked. Strictly speaking that means
all rights reserved (cf. Nix packaging, which marks these binaries
`unfree`). They are kept here on the basis of evident author intent
(published freely and expressly for engine testing, with source
included) plus 15+ years of uncontested ecosystem-wide mirroring by
engine projects. If you are the rights holder and want them removed,
they will be.
