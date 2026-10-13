# Vendored but not wired into a suite

None at present.

`halt_bug.gb` and `interrupt_time.gb` report on screen only (text in the
tilemap, then a `jr $` trap), so they cannot use the serial or cart-RAM
channel. They are wired in `core/tests/blargg_screen.rs`, which compares the
final screen with a golden hash that was checked by eye to read "Passed".
