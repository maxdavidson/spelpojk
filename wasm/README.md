# spelpojk-wasm

A `wasm-bindgen` bridge over the core for browser frontends. The browser
player builds it (see [`web/`](../web/README.md)); you normally do not build
it by hand. The generated glue is the
`spelpojk-wasm` npm package in this directory.

```sh
npm run build   # in this directory: dist/release and dist/debug
npm test        # the bridge tests, run in Node
```

| Folder | Profile | Output | Used by |
|---|---|---|---|
| `dist/release/` | `wasm-release` | `web` target, names and producers stripped, `wasm-opt -Oz` | the browser build (default export) |
| `dist/debug/` | `wasm-debug`, DWARF kept | `web` target | `vite` dev (`development` condition) |

The `web` target makes the page call `init()` (the default export) to load
the module. The worker does this before it reports ready, so nothing reaches
the core before it exists.

Every build and test starts with `scripts/check-bindgen.mjs`. It fails unless
the installed `wasm-bindgen` and `wasm-bindgen-test-runner` are the exact
version `Cargo.lock` pins. Install both with the command the check prints.
`wasm-opt` comes from the `binaryen` dev dependency.

## Wasm features

`.cargo/config.toml` enables `simd128` and `tail-call`. The shipped module
contains both kinds of instruction (`wasm-tools validate` fails without them),
so it will not compile on a browser that lacks them. Safari 27.0 on macOS
compiles the shipped module; iOS and other browsers have not been tested.
`extended-const` is not enabled because the module does not use it.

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

## Size

The shipped `.wasm` is about 67 KB, down from 105 KB: the name and producers
sections are removed, and `wasm-opt -Oz` runs last (about 10% on the code).
The debug build keeps names and DWARF, so it is much larger.

## API

`Engine` mirrors the core. Methods are camelCase in JS (set with `js_name`
in `src/lib.rs`); the constructor is `new Engine(rom)`.

| Method | Notes |
|---|---|
| `new(rom)` | Validates the header; throws an `Error` instead of panicking. |
| `tickCycles`, `framesCompleted` | Running the machine. `tickCycles` returns the cycles run. |
| `copyCompletedFrameBgr555(out)` | Copies the last complete frame into a `Uint16Array` (160x144). Returns 0 when `out` is too short. |
| `setButtonMask(mask)` | Sets every button at once: bit `1 << button` is held while set. A button left out is released. The page sends its whole mask each change. |
| `audioFramesAvailable`, `copyAudioStereo(out)`, `consumeAudio(n)` | Allocation-free audio: 44.1 kHz stereo `i16`. |
| `saveBattery`, `loadBattery`, `batteryWrites` | Battery RAM as bytes; persistence is the page's job. |
| `rumble` | MBC5 rumble motor state. |

`Button` is an enum exported to JS: `Right` = 0, `Left`, `Up`, `Down`, `A`,
`B`, `Select`, `Start` = 7. A button's mask bit is `1 << button`.

The MBC3 real-time clock reads the browser's `Date.now()`, so RTC games
keep real time without help from the page.

Panics go to `console.error` (the panic hook is installed on instantiation).
