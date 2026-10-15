# spelpojk-wasm

A `wasm-bindgen` bridge over the core for browser frontends. The browser
player builds it (see [`web/`](../web/README.md)); you normally do not build
it by hand. The generated glue is the
`spelpojk-wasm` npm package in this directory.

```sh
npm run build   # in this directory: dist/release, dist/debug and dist/node
```

| Folder | Profile | `wasm-bindgen` target | Used by |
|---|---|---|---|
| `dist/release/` | `wasm-release` | `bundler` | the browser build (default export) |
| `dist/debug/` | `wasm-debug`, DWARF kept | `bundler` | `vite` dev (`development` condition) |
| `dist/node/` | `wasm-release` | `experimental-nodejs-module` | Node (`node` condition) |

The `wasm-bindgen` CLI must match the crate's `wasm-bindgen` version exactly;
the build checks this first. The `node` condition comes before `development`,
so Node never gets the bundler glue.

## Wasm features

`.cargo/config.toml` enables `simd128`, `tail-call` and `extended-const`.
Those are supported by the latest stable Chrome and Safari (macOS and iOS),
and stable Rust accepts them without an unstable-feature warning. The output
renders the same frames as the default build, and it is no faster on
dmg-acid2 (SIMD only helps hand-written vector code).

Left out, with reasons:

- `atomics` (threads): needs a nightly toolchain and a shared-memory build;
  stable Rust produces a non-shared memory.
- `exception-handling`, and `panic = "unwind"`: stable emits no exception
  instructions, so panics still abort. Unwinding needs a nightly toolchain
  with `-Zbuild-std`, and the exnref form needs Node.js 22.22.3 or newer.
- `relaxed-simd`, `memory64`, `multi-memory`: stable Safari only has them in
  Technology Preview.
- `gc`, `wide-arithmetic`: the flags are unstable on stable Rust, `gc` emits
  nothing here, and `wide-arithmetic` has no browser data.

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
