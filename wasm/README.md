# spelpojk-wasm

A `wasm-bindgen` bridge over the core for browser frontends. The browser
player builds it (see [`docs/web-player.md`](../docs/web-player.md)); you
normally do not build it by hand. The generated glue is the
`spelpojk-wasm-glue` npm package in this directory.

```sh
cargo build -p spelpojk-wasm --target wasm32-unknown-unknown --profile wasm-release
wasm-bindgen --target bundler --out-dir wasm \
  target/wasm32-unknown-unknown/wasm-release/spelpojk_wasm.wasm
```

The `wasm-bindgen` CLI must match the crate's `wasm-bindgen` version
exactly; `npm run build:wasm` checks this.

## API

`Engine` mirrors the core:

| Method | Notes |
|---|---|
| `new(rom)` | Validates the header; throws an `Error` instead of panicking. |
| `step_frame`, `tick_cycles`, `tick_to_vblank`, `frames_completed` | Running the machine. |
| `copy_completed_frame_bgr555(out)` | Copies the frame into a `Uint16Array` (no allocation). `completed_frame_rgba` returns a fresh RGBA copy instead. |
| `set_button(index, pressed)` | 0 Right, 1 Left, 2 Up, 3 Down, 4 A, 5 B, 6 Select, 7 Start. |
| `audio_frames_available`, `copy_audio_stereo(out)`, `consume_audio(n)` | Allocation-free audio: 44.1 kHz stereo `i16`. `take_audio` is the simple form. |
| `save_battery`, `load_battery`, `battery_writes` | Battery RAM as bytes; persistence is the page's job. |
| `rumble` | MBC5 rumble motor state. |

The MBC3 real-time clock reads the browser's `Date.now()`, so RTC games
keep real time without help from the page.
