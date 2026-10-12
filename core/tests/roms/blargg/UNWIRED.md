# Vendored but not wired into a suite

These ROMs are present and were run by hand, but are not in any
`core/tests/blargg_*.rs`. Each is a known gap in the harness rather than a
green/red signal, so wiring them would add a test that only ever burns
its cycle ceiling. Move an entry here -> to a suite once it reports.

## `halt_bug.gb`

Blargg's HALT bug check (IME=0 + interrupt pending -> the byte after
HALT is fetched twice). `cpu_interrupts::halt_bug_*` covers the
behaviour with synthetic ROMs, but this would be the vendor's own.

Why unwired: issues no serial transfers and writes no cart-RAM report,
so `run_rom` reports a timeout with empty output. Suspected to be the
shell's own startup path rather than the bug under test. Raising the
serial interrupt on transfer completion (a completed transfer in
`Serial::tick` -> `Interrupts::SERIAL`) was tried and did not unblock it: the ROM never
reaches a transfer.

## `interrupt_time.gb`

Measures interrupt dispatch cycles, slow and fast CPU, asserting 13
either way; reports via serial plus `check_crc`. CGB-required (it calls
`cpu_fast`), so it must boot in CGB mode.

Why unwired: same symptom as `halt_bug` - no serial output at all.
Being CGB-only, the emulated seconds it wants may also exceed
`ROM_BUDGET_CHUNKS`; raise that before treating it as an emulator gap.
