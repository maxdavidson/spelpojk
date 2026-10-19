# SPELPOJK — a Game Boy Color demo

A 77-second looping demo (48 bars of music), CGB only, in a 32 KB ROM.

```sh
demo/build.sh        # needs RGBDS (brew install rgbds) and Python 3
```

The build writes `demo/spelpojk-demo.gbc`, the committed ROM, and a `.sym` file
for debuggers in `roms-local/`. `tools/gen.py` generates every asset at build time: tiles, maps,
colour ramps, sine tables, the texts and the song. Nothing is drawn by hand
except the 6x7 font.

## Parts

1. **Rotating logo.** A chrome logo turns about its horizontal axis over copper
   bars and a three-layer starfield.
2. **Plasma.** An animated plasma with a sine scroller of 8x16 sprites.
3. **Main.** A wobbling logo with a moving shine, 40 depth-sorted,
   colour-cycled bobs, and a rainbow scroller that has a rippling reflection.

## Tricks

- **A per-scanline register file.** Each frame the main loop fills a table
  with SCX, SCY, WX and four colours of BG palette 0 for every line. The STAT
  mode-0 interrupt copies line y+1's entries in during line y's HBlank.
  Palette RAM stays writable through mode 2, so the palette is written first.
  The tables are double-buffered, and the VBlank handler swaps them and loads
  line 0.
- **Thousands of colours.** Rewriting palette 0 on every line gives the copper
  bars, the gradients, the chrome shading and the rainbow text their own
  colours per line, far past the 56 BG colours the hardware has at once.
- **Rotation from SCY.** For the rotating logo, each line picks the logo row it
  shows (row = k·32/band height), mirrored on the back side, with brightness
  following the angle.
- **Reflection from SCY.** The water lines read the scroller's rows back in
  reverse, with a small SCX/SCY ripple and a darker palette.
- **Plasma from one static tilemap.** The map holds a fixed 28-phase pattern
  (tile = phase mod 4, palette = phase / 4). Per-line SCX and SCY warp it, and
  the 28 colours cycle through a 256-step ramp (fire, ocean, acid) every frame.
- **A curtain from the window.** The window covers the screen with a black,
  BG-priority tile. Its WX is set on every line, so the edge is a moving sine.
  Only the CPU writes are needed, no tiles change.
- **Double speed.** The CPU runs at 8 MHz so the ~100-cycle HBlank handler
  leaves room for the frame's work. The VBlank handler re-enables interrupts
  before the music runs, so the music never delays line 0's HBlank.
- **Depth-sorted sprites.** On CGB, a lower OAM index draws on top. The bobs
  are written near-first, in three depth classes with their own tiles and
  palettes.
- **Stereo ping-pong.** The arpeggio channel switches speakers on every note
  through NR51. A 4-channel tracker plays it: a lead with delayed vibrato,
  per-frame arpeggios, a wave-channel bass, and noise drums driven by
  per-frame NR43 sequences. Kicks flash the backgrounds and the logo.

`wLate` (`$CC02`) counts frames the main loop finished too late for. It goes
up by one per loop, on part 3's second frame, while the curtain is closed.
