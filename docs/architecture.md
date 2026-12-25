# Architecture

How the `spelpojk-core` crate works. The crate-level map is in
[`core/README.md`](../core/README.md); the evidence behind the choices
described here is in [`decisions.md`](decisions.md), and the constants that
were fitted to test suites are listed in [`accuracy.md`](accuracy.md).

References: Pan Docs (the default hardware reference), Gekkio's *Game Boy:
Complete Technical Reference*, and the source of SameBoy and Gambatte, whose
test suites and code settle the behaviour Pan Docs leaves open. Code
comments cite the source for each behaviour.

## 1. Clocks and units

Three clocks coexist, and `time.rs` types the boundary between them:

| Unit | Rate | Who counts in it |
|---|---|---|
| T-cycle (dot) | 4,194,304 Hz, the master clock | PPU, APU, and the cycles `Engine::tick_cycles` takes |
| M-cycle | 4 T-cycles at normal speed, 2 in CGB double speed | CPU, timer, serial, OAM DMA |
| CPU T-cycle | the M-cycle's 4 sub-steps | timer and serial internals (`TCycles::cpu_scaled`) |

In double speed the CPU and the devices on its clock (timer, DIV, serial,
OAM DMA) run twice as fast against the master clock; the PPU and APU do not.

## 2. The scheduler

`engine/tick.rs` drives everything one M-cycle at a time:

```
loop over instructions (Engine::tick_cycles):
  run_instruction:
    if a VRAM DMA holds the CPU: tick the devices for those M-cycles, return
    loop over M-cycles:
      cpu.step_with(bus, ..)      # the CPU's bus access for this M-cycle
      timer.tick(t_cpu)           # CPU clocks
      apu.tick(t, div_bit)        # master clocks; DIV's bit clocks the sequencer
      serial.tick(t_cpu, counter) # clocked from the timer's counter
      ppu.tick(t)                 # dot by dot
      oam_dma_tick()              # one byte per M-cycle
  drain one HDMA block if the PPU entered HBlank
```

Ordering within an M-cycle matters and is fixed: **the CPU's access
happens at the start of the M-cycle, before the devices advance through
it.** So a register write is seen by every dot of that M-cycle, and an
event a device raises during the M-cycle (an interrupt request, a TIMA
increment) is visible to the CPU's access in the next one. The interrupt
check at the end of an instruction happens before the devices tick that
instruction's last M-cycle, which is what the Mooneye interrupt timing tests
require.

Hardware writes some registers part-way through the M-cycle instead; where
that matters it is modelled per register (see the PPU and timer sections).

## 3. CPU

The SM83 is a micro-op machine (`cpu/micro.rs`, `cpu/step.rs`). Each
opcode has a table of micro-ops, one bus access or idle cycle per M-cycle:
`FetchOpcode`, `ReadImm8`, `Read8`, `Write8`, `PushHi`/`PushLo`,
`PopLo`/`PopHi`, `Internal`, plus zero-cost steps that ride along
(`SetPc`, `CondSkip`, `Commit`, `StopEffect`). `step_with` runs one
instruction and calls back after each M-cycle's bus access, which is where
the scheduler ticks the devices. Register and flag effects are applied by `commit`, which makes no bus access.

- **Interrupts:** dispatch is its own five-M-cycle table (`DISPATCH`):
  fetch, two idle cycles, push PC high, re-sample IE, push PC low, jump.
  Writing IE during the push can cancel the dispatch (`ie_push`). EI takes
  effect after the next instruction.
- **HALT:** idles until `IE & IF` is non-zero; a wake costs one M-cycle,
  then dispatch or a fetch. With IME clear and an interrupt already
  pending, HALT triggers the halt bug (the next byte is read twice).
- **STOP:** resets DIV and performs an armed CGB speed switch. After a
  switch the CPU halts for about 0x20008 T-cycles unless an interrupt
  arrives. Without a switch it idles until a button line goes low; the
  devices keep running meanwhile, which hardware's do not. A held button
  exits STOP at once.
- **Undefined opcodes** hang the CPU; nothing wakes it.
- The legacy executor (`cpu/exec.rs`, `cpu/flow.rs`) is compiled for tests
  only. `cpu/step_tests.rs` uses it as an oracle: every opcode, at random
  states, must make the same accesses in the same M-cycles.

## 4. Memory and the bus

`bus.rs` is the CPU's view of the address space; `memory.rs` holds the
storage and I/O registers; mappers live under `cartridge/`.

| Range | Owner |
|---|---|
| `$0000-$7FFF`, `$A000-$BFFF` | Cartridge: ROM banks, RAM, mapper registers, MBC3 RTC |
| `$8000-$9FFF` | VRAM (two banks on CGB) |
| `$C000-$DFFF`, echo `$E000-$FDFF` | WRAM (bank 1 switchable to 1-7 on CGB) |
| `$FE00-$FE9F` | OAM |
| `$FEA0-$FEFF` | Unusable: reads `$00` on DMG while OAM is reachable |
| `$FF00-$FF7F` | I/O registers, routed to joypad, serial, timer, APU, PPU, DMA |
| `$FF80-$FFFE`, `$FFFF` | HRAM, IE |

Reads through `Engine::read` are side-effect free and ignore the PPU's
locks, for debuggers and tests.

**PPU locks.** The PPU publishes which accesses it blocks, separately for
reads and writes, because hardware locks them over slightly different
dots: OAM reads from the line start until mode 0 is visible, OAM writes
except at dots 0 and 80, VRAM from mode 3. A blocked read returns `$FF` and
a blocked write is dropped.

**OAM DMA** (`$FF46`) copies one byte per M-cycle after a two-M-cycle
start delay (a restarted transfer keeps the bus through the delay). While it
runs, the CPU reaches only HRAM and I/O. An access on the same bus as the
transfer's source conflicts:

- a read returns the byte the DMA reads in that M-cycle;
- a write is dropped, but its value is on the bus, so the DMA copies it into
  OAM instead of the source byte (ANDed with WRAM's byte when the source is
  WRAM, on DMG).

DMG has two buses: VRAM, and the cartridge with WRAM. CGB puts WRAM on a
bus of its own, reads `$FF` from sources at `$E000` and up, and during a
cartridge-bus transfer swaps WRAM banks for some accesses. Sources at
`$E000` and up read WRAM on DMG.

**VRAM DMA** (CGB, `$FF51-$FF55`): a general-purpose DMA copies at once
and holds the CPU for 8 M-cycles per 16-byte block (16 in double speed),
plus 2. An HBlank DMA copies one block per HBlank: the PPU flags the
HBlank, the scheduler copies the block after the instruction and holds the
CPU the same way.

**OAM corruption bug** (DMG): a CPU access to `$FE00-$FEFF` while the PPU
scans OAM in mode 2 corrupts the row being scanned, with different
formulas for reads, writes, and the increment cases (INC/DEC rr, PUSH, POP,
`LD A,(HL+)`). The PPU publishes the row (`dot / 4`) to `memory.rs`.

## 5. PPU

`ppu.rs` runs the line and mode timing and the STAT logic; `ppu/fifo.rs`
draws mode 3.

### Lines and modes

A frame is 154 lines of 456 dots. On visible lines (0-143):

| Dots | Internal mode |
|---|---|
| 0-79 | 2, OAM scan |
| 80 until the 160th pixel is out | 3, drawing; the pipeline starts at dot 84 |
| the rest | 0, HBlank |

Lines 144-153 are mode 1 (VBlank). The first line after the LCD turns on
starts at dot 4, has no OAM scan (it reads mode 0 until mode 3), and
locks nothing until mode 3. On line 153, LY reads 153 for one M-cycle and
then 0.

### STAT and interrupts

Two views of the mode exist, because hardware raises the STAT interrupt
on internal events but shows the mode bits slightly later:

- **Interrupt edges** use the internal mode: mode 2 at the line start
  (4 dots late on line 0), mode 0 at the end of mode 3, mode 1 at line 144
  (4 dots in), and LY=LYC from the line start. The STAT interrupt is the
  rising edge of the OR of the enabled sources.
- **The mode bits** lag the internal mode by one dot on DMG and two on CGB.
  The LY=LYC flag is compared from dot 4.

LY=LYC on line 153 compares against 153, then no line, then 0. With the
LCD off, LY reads 0, the mode bits read 0, and the LY=LYC flag and its part
of the interrupt line keep their value; turning the LCD on compares LY=0
with LYC at once. On DMG a STAT write briefly enables every source (the
STAT write bug), which does nothing with the LCD off.

### The pixel pipeline (mode 3)

`ppu/fifo.rs` follows SameBoy's model, one dot at a time:

- **Fetcher:** six one-dot steps (tile number, low byte, high byte, two dots
  each) then a push, which waits until the background FIFO is empty. The
  tile column comes from SCX and the X position, the row from LY+SCY, or the
  window's own line counter in the window.
- **Background FIFO:** eight pixels; each line starts with eight junk
  pixels. The X position starts at -16; pixels popped at negative positions
  are dropped, which is also how SCX's fine scroll (`SCX & 7`) is applied.
- **Objects:** the OAM scan picks the first ten objects on the line, in OAM
  order, fetched in X order. When an object's X matches, the fetch waits
  for the background fetcher to reach its high-byte step with pixels in the
  FIFO, then takes six dots. Its row is overlaid on the object FIFO (a
  pixel lands where the FIFO is transparent, or on CGB over a later OAM
  index).
- **Window:** starts when the WY condition has latched and WX matches the
  next pixel. It clears the FIFO and restarts the fetcher on the window map.
  The WY condition latches when LY equals WY while the window is enabled,
  checked every dot, and resets each frame.
- **Mixing:** background against object priority (the OAM behind-BG flag,
  CGB tile priority, LCDC bit 0). The LCD colours a pixel seven dots after the
  FIFO pops it, so palette writes reach pixels already popped. On DMG a
  palette write reads old OR new for its first dot.

Mode 3 ends when the 160th pixel is out, so its length (172 dots plus SCX
scroll, objects and the window) comes out of the simulation rather than a
formula, and registers written during mode 3 affect the pixels still to
come.

The frame being drawn goes into a back buffer; at line 144 it swaps with
the front buffer that `Engine::completed_frame` returns. Pixels are BGR555;
DMG shades come from `DMG_GRAY`.

## 6. Timer, DIV and serial

`timer.rs` keeps a 16-bit internal counter, DIV is its high byte. TIMA
increments on falling edges of one counter bit (chosen by TAC) ANDed with
the enable bit, so writes to DIV or TAC that drop that signal also
increment TIMA. An overflow leaves TIMA at `$00` for one M-cycle, then
reloads TMA and requests the interrupt; writes in that window behave as on
hardware.

The serial port's internal clock is divided from the same counter: a bit
shifts on each falling edge of counter bit 8 (bit 3 with CGB's fast
clock), and SB shifts in a 1 per edge, since no partner is connected. A
transfer completes after eight edges, so its length depends on the counter's
phase when SC was written.

## 7. APU

`apu.rs` and `apu/` model the register file with its read masks, NR52
power, the frame sequencer (length counters at 256 Hz, sweep at 128 Hz,
envelopes at 64 Hz), the two square channels, the wave channel and the
noise LFSR. Channel outputs are mixed through NR50 and NR51 into stereo
and resampled to `i16` at the rate the host sets (44.1 kHz by default).

Hardware details that are modelled: DMG length counters running while the
APU is off, the trigger and length quirks, wave RAM access while
the channel plays, and the square duty position surviving a trigger. The
frame sequencer steps on the falling edge of DIV bit 4 (bit 5 in double
speed), so a DIV write can step it early.

## 8. Cartridges

`cartridge/header.rs` parses the header; `cartridge/mapper/` implements
none, MBC1 (including MBC1M multicarts, detected by a second Nintendo logo),
MBC2, MBC3 with the RTC, and MBC5 with rumble. The RTC reads time through
the `RealTimeClock` trait the host injects; battery RAM, with the RTC
appended in the VBA/BGB layout, travels as bytes.

## 9. Power-on state

There is no boot ROM. The engine starts at `$0100` in the state the boot
ROM leaves: CPU registers, I/O registers, the APU powered on, DIV's counter
at `$ABCF` on DMG, and on DMG the Nintendo logo and (R) tiles in VRAM.
`Engine::new` picks `SystemMode` from the header's CGB flag;
`Engine::new_in_mode` forces one. CGB running a DMG cartridge in
compatibility mode is not modelled.

## 10. Save states

`Engine::save_state` collects a snapshot from every component, including
the pixel pipeline mid-line. The tick functions return between instructions,
with no VRAM DMA stall left to run, so a state holds neither. The wire format is an envelope (magic, version,
body length) followed by a `postcard` body. Because `postcard` is not
self-describing, `SAVE_STATE_VERSION` must be bumped whenever a serialized
struct changes; a state from another version is rejected, not
misdecoded. `Engine::load_state` checks the mode and ROM identity, then the
PPU, APU, memory and cartridge each validate their part of the state
(`check_snapshot`) before anything is applied, so a bad state is refused
without leaving the engine half-restored.
