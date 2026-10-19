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

`.cargo/config.toml` enables `simd128`. The shipped module contains SIMD
instructions (`wasm-tools validate` fails without it), so it will not compile on
a browser that lacks it. Safari 27.0 on macOS compiles the shipped module.
`extended-const` is not enabled because the module does not use it.

Left out, with reasons:

- `tail-call`: turned off with `-tail-call`, because rustc turns it on by
  default. Safari on iOS 27.2 crashes the page, with no error and nothing in Web
  Inspector, when wasm runs a `return_call` into a JS import. js-sys's
  `Date::now` wrapper compiles to exactly that, and only MBC3 clock games
  (Pokémon Silver, Crystal and its hacks, for example) reach it. The `wasm-opt` step does not
  pass `--enable-tail-call` either, so it cannot add tail calls back, and it
  fails if one appears.

- `atomics` (threads): needs a nightly toolchain and a shared-memory build;
  stable Rust produces a non-shared memory.
- `exception-handling`, and `panic = "unwind"`: stable emits no exception
  instructions, so panics still abort. Unwinding needs a nightly toolchain
  with `-Zbuild-std`, and the exnref form needs Node.js 22.22.3 or newer.
- `relaxed-simd`, `memory64`, `multi-memory`: stable Safari only has them in
  Technology Preview.
- `gc`, `wide-arithmetic`: the flags are unstable on stable Rust, `gc` emits
  nothing here, and `wide-arithmetic` has no browser data.

## Size and speed

The shipped `.wasm` is about 74 KB (it was 68 KB before the `wasm-release`
profile moved from opt-level `s` to 3, which is about 11% faster in V8). The name
and producers sections are removed, and `wasm-opt` runs last. It runs
`--flatten --rereloop -Oz`: that is 8% smaller than the raw module and as fast
as it, whereas plain `-Oz`, `-Os`, `-O2` and `-O3` shrink it by about the same
but run 4-7% slower in V8. Measured on Node 26 only; Safari and Firefox have not
been measured. See `docs/benchmarking.md` for how to measure.

Things measured and left alone (no speed change within about 1%, or a bad
size trade): `simd128` and `tail-call` (the module is 2% smaller and runs the
same without them; `tail-call` has since been dropped, see above), fat or
thin LTO, `-C llvm-args=-inline-threshold=` below 1000, `panic = "abort"`
(already the behaviour), the wasm stack size (the 1 MiB default; the engine
needs more than 64 KiB and works with 256 KiB), `-C relocation-model`,
`--lto-O3`. The debug build keeps names and DWARF, so it is much larger.

## API

`Engine` mirrors the core. Methods are camelCase in JS (set with `js_name`
in `src/lib.rs`); the constructor is `new Engine(rom)`.

| Method | Notes |
|---|---|
| `new(rom)` | Validates the header; throws an `EngineError` instead of panicking. |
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

## Errors

A failed call throws an `EngineError` (`src/js/errors.js`), which is an
`Error` with two more fields:

- `code`: a stable name to branch on. Codes do not change when the wording does.
- `details`: the values the message is built from, such as `{ size: 16 }`.
  Numbers are JS numbers, and names are strings.

`message` and `stack` are as for any `Error`. The stack is taken where the
bridge throws, so it points into the failed call.

| Code | Thrown by | `details` |
|---|---|---|
| `rom.too-short` | `new`, `inspectRom`: under 0x150 bytes | `size` |
| `rom.bad-checksum` | `new`, `inspectRom`: header checksum | |
| `rom.size-mismatch` | `new`, `inspectRom`: file size vs header | `actual`, `expected`, `banks` |
| `rom.unknown-rom-size` | header ROM-size byte | `byte` |
| `rom.unknown-ram-size` | header RAM-size byte | `byte` |
| `rom.unknown-cartridge-type` | header cartridge-type byte | `byte` |
| `rom.unknown-destination` | header destination byte | `byte` |
| `rom.unsupported-mapper` | `new`: a mapper the core does not implement | `mapper` |
| `rom.invalid-title` | title is not UTF-8 (not reached through the API) | `validUpTo` |
| `save.too-short` | `loadState`: shorter than the envelope | `len`, `needed` |
| `save.bad-magic` | `loadState`: not a save state | `magic`, `expected` |
| `save.unsupported-version` | `loadState`: written by another build | `found`, `expected` |
| `save.length-mismatch` | `loadState`: length field vs buffer | `declared`, `len` |
| `save.corrupt` | `loadState`: body does not decode | |
| `save.trailing-bytes` | `loadState`: bytes after the body | `extra` |
| `save.rom-mismatch` | `loadState`: taken from another ROM | `found`, `expected` |
| `save.mapper-mismatch` | `loadState`: another mapper | |
| `save.mode-mismatch` | `loadState`: another hardware mode | `found`, `expected` (`dmg` or `cgb`) |
| `save.invalid-field` | `loadState`: a field holds an impossible value | `field` |
| `save.encode-failed` | `saveState`: the state cannot be encoded | |
| `save.too-large` | `saveState`: body exceeds the envelope's length field | `len` |

The mapping is in `src/error.rs`, one `From` impl per core error type.
