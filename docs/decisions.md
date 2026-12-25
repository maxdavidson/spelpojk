# Design decisions

Why the core and frontends are built the way they are. Each entry gives the
decision, the reason, and the evidence or alternative that settled it.
Newest decisions are not marked separately; `git log` has the dates.

## Core structure

### The core does no platform I/O

Files, clocks, audio and video devices stay in the frontends; the core
takes and returns data, and the RTC reads time through an injected
`RealTimeClock`. One core then runs natively, in wasm (no OS clock, no
files) and headless in the MCP server, and tests drive it without fakes.

### Typed cycle units

`MCycles`, `TCycles` and `Speed` (`time.rs`) type the handoff between the
CPU and the devices. Every early timing bug was a unit mix-up (M against T,
or CPU clocks against master clocks in double speed); the types make those
compile errors.

### A flat bus over owned devices

`Bus` borrows the devices for one access at a time instead of the devices
holding references to each other. Routing, PPU locks and DMA conflicts live
in one place, and the borrow checker sees disjoint borrows.

## CPU

### Micro-op tables and a per-M-cycle executor

Each opcode is a table of micro-ops, one bus access per M-cycle, and
`step_with` ticks the devices after each one. The previous executor ran whole
instructions and ticked the devices afterwards, so a write landed at the
end of its instruction instead of its own M-cycle, and the timing tests
that read or write mid-instruction failed. Several timing tests failed
before the change; switching the engine to per-M-cycle stepping fixed many
of them, including every `mem_timing` test. (The plan and log were removed from the
tree; they are in git at `04007a8`, `docs/history/micro-op-cpu-plan.md`.)

### The legacy executor as a test oracle

The old executor is kept under `cfg(test)`. The oracle runs every opcode at
random states through both and requires the same accesses, in the same
M-cycles, with the same results. Retiring it needs a symbolic resolver for
the expected traces, which is not written.

### The interrupt check before the last M-cycle's devices tick

At the end of an instruction the CPU checks IE & IF before the devices
advance through that instruction's last M-cycle. Checking after them was
tried: it fixed Mooneye `stat_lyc_onoff` but broke `di_timing`,
`halt_ime1_timing2` and two `intr_2` tests. The LCD-on case is handled
instead by raising the LY=LYC interrupt within the LCDC write.

## PPU

### Mode 3 drawn dot by dot through a pixel FIFO

The renderer used to draw a whole line at its end, and mode 3's length came
from a formula (172 + SCX + object and window penalties). That cannot
express a register written during mode 3, or a window enabled or disabled
mid-line, and the formula needed a 3-dot fudge for objects. The pixel
pipeline (`ppu/fifo.rs`) follows SameBoy's `display.c`, which is
MIT-licensed and passes the Mooneye and Gambatte suites. With it, cgb-acid2,
dmg-acid2 and every Mooneye test pass, and the pipeline alone raised the
Gambatte pass count.

### Interrupt edges and visible mode bits as two views

Hardware raises the STAT interrupt on internal mode changes and shows the
mode bits slightly later. Modelling one mode with two views (the internal
one for interrupt edges, a lagged one for the STAT bits) passes the Mooneye
`intr_2` set. The lag is one dot on DMG and two on CGB: a 4-dot lag fits
the base timings equally well, but only one dot reproduces Mooneye's object
penalties (`floor(P/4)` M-cycles) without a fudge.

### Separate read and write locks

OAM and VRAM lock reads and writes over slightly different dots (Mooneye
`lcdon_timing` against `lcdon_write_timing`), so `PpuLocks` carries four
flags rather than two.

## Timing calibration

### Fitting to suites, and recording it

Where hardware documents leave a timing open, values were fitted to a test
suite and swept against every other suite before being kept. Each fitted
value is listed in [`accuracy.md`](accuracy.md) with the tests that pin it,
so it can be revisited when the model improves rather than tuned further.

### Gambatte and Mealybug as oracles

Mooneye is small and precise; Gambatte has a large set of hardware-verified
ROMs covering combinations Mooneye does not, and Mealybug checks mid-line
PPU effects by screenshot. A change is kept only if Mooneye, the vendored
suites and the Gambatte score all hold or improve.

## DMA

### OAM DMA as a per-M-cycle transfer with bus conflicts

The DMA copies one byte per M-cycle and conflicts with CPU accesses on the
bus it reads. The conflict values (the byte the DMA reads, CPU writes
landing in OAM) come from Gambatte's `oamdma` tests and source. The repo's
own DMA tests run the CPU from HRAM during the transfer, as real code must:
on DMG the CPU would otherwise fetch the bytes being copied from WRAM.

### VRAM DMA holds the CPU

GDMA and HBlank DMA blocks used to copy instantly with the CPU running.
They now stall it for the transfer's length, which Gambatte's `dma` cycle
tests measure.

## Power-on

### No boot ROM

The engine starts at `$0100` in the boot ROM's final state: registers, I/O,
APU, DIV phase, and on DMG the logo in VRAM. That avoids distributing a boot
ROM, but every piece of state the boot ROM leaves has to be reproduced:
Mealybug's object tests draw the boot ROM's (R) tile, and Mooneye's boot
tests pin DIV, the serial clock phase and the I/O values.

## Save states

### A versioned envelope around `postcard`

`postcard` is compact and fast but not self-describing: a state from a
different build decodes into garbage instead of failing. The envelope
(magic, version, body length) rejects such states up front, and the
version is bumped with every change to a serialized struct.

## Frontends

### Desktop: paced by the audio device

The desktop player produces frames until the audio backlog reaches its
target, so speed follows the sound card's clock and there is no drift
between the two.

### Web: paced by the audio ring, or by wall-clock time

At 1x with sound on over the shared-memory ring, the ring's fill sets the
pace: a timer in the worker runs the core to keep the ring at its target, and
the page's animation frames only present what it has made. Otherwise (sound
off, another speed, the device stopped reading the ring, or no shared ring),
the browser player converts elapsed wall-clock time into master clocks each
animation frame. One emulated frame per `requestAnimationFrame` would run
twice as fast on a 120 Hz display and slow in a throttled tab. Audio stays
level because the APU produces samples per unit of emulated time. See
[`ios-timers.md`](ios-timers.md) for the pacing decision record.

### MCP: deterministic, frame-addressed tools

Only the `input` tool advances the emulator, by an explicit schedule of
frames. The same schedule from the same state gives the same frames, which
lets an agent reproduce a bug. Save states and battery files are scoped by
session, apart from the desktop player's files.
