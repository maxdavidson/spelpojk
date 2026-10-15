# spelpojk web player

A browser frontend for the core, built with React and Vite on top of the
[`spelpojk-wasm`](../wasm/README.md) bridge. The bridge's generated glue is
the `spelpojk-wasm` package in `../wasm/`, a second npm workspace.

## Running

You need the `wasm32-unknown-unknown` target and the `wasm-bindgen` CLI at
exactly the crate's version (the build checks it and prints the install
command if it differs).

```sh
# From the repository root, once: installs both workspaces.
npm install

# From web/:
npm run dev        # debug wasm build, then the Vite dev server
npm run build      # release wasm build, typecheck, production bundle in dist/
```

The glue for `spelpojk-wasm` is generated into `../wasm/dist/debug/` and
`../wasm/dist/release/` by the build, and is not committed. The package's
`development` export picks the debug build under `vite dev`; everything else
gets the release build.

## Playing

Drop or pick a `.gb`, `.gbc` or `.zip`. Zip archives are unpacked in the
browser with `DecompressionStream`, so there is no inflate library.

| Input | Keys |
|---|---|
| D-pad | Arrows, or WASD |
| A / B | X / Z, or K / J |
| Start / Select | Enter / Backspace or Shift |

Gamepads and on-screen touch controls work too. Every source sets its own
bits of the button mask, so two sources can be held at once.

## How it is put together

| Path | Contents |
|---|---|
| `src/emulator/Emulator.ts` | Owns the wasm `Engine`, the clock and the audio pump; no React or DOM. |
| `src/emulator/frameRenderer.ts` | BGR555 frame to canvas. |
| `src/emulator/input.ts`, `buttons.ts` | Keyboard, gamepad and touch into one button mask. |
| `src/emulator/storage.ts` | IndexedDB library: each ROM stored with its battery save. |
| `src/emulator/zip.ts` | ZIP container parsing and CRC-32. |
| `src/audio/` | AudioWorklet processor and the shared ring buffer it reads. |
| `src/components/` | ROM picker, screen, touch controls, fullscreen. |

**Pacing.** Emulation runs on wall-clock time, not on display refreshes.
Each animation frame converts the elapsed time into master clocks (4,194,304
a second) and runs exactly that many, carrying the remainder forward. Speed
is then right at any refresh rate, and because the APU produces 44,100
samples a second of emulated time, the AudioWorklet's buffer stays level.
Drawing happens whenever the browser composites; nothing depends on it.

**Saves.** Battery RAM is written to IndexedDB, beside the ROM it belongs
to, every 30 seconds while it changes and when the page is hidden.
</content>
