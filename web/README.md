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
npm run dev:https  # the same over HTTPS with a self-signed certificate, on the LAN
npm run build      # release wasm build, typecheck, production bundle in dist/
npm run logo       # redraw the icons and the wordmark, after editing scripts/logo.mjs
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

In a game, V changes the speed, B the frame blend and G the pixel grid. Escape
resumes from the pause menu. In the library, Enter or Space plays the focused
game and Delete removes it, after asking.

A long press or a right-click on a game opens its menu, as does Shift+F10. It
exports the battery save as a `.sav`, imports one from another emulator, or
deletes the game.

Gamepads and on-screen touch controls work too. Every source sets its own
bits of the button mask, so two sources can be held at once.

### Installing and offline

The player is a PWA. `public/manifest.json` makes it open standalone from the
home screen (Share, then Add to Home Screen, on iOS). The service worker,
built by `vite-plugin-pwa` only, precaches the app shell, the emulator worker,
the wasm core and the icons, so a ROM already in the library plays with no
network. It is registered in `src/main.tsx` in production builds only.

A new version downloads in the background and is swapped in from the library, by
itself if the library has not been touched since it opened, and otherwise by the
Update button there. A game is never reloaded mid-play. The About sheet shows the
version and checks for a new one (see `src/update.ts`).

A service worker needs a secure origin, so offline support is tested on
`localhost` or over HTTPS, not on a plain `http://` LAN address.

## How it is put together

| Path | Contents |
|---|---|
| `src/emulator/emulator.worker.ts` | The core, the frame clock, the presentation and the audio production. Runs in a worker, so a busy page cannot stall the game. |
| `src/emulator/Emulator.ts` | The page's side of the worker: starts it, relays requests, keeps the UI's values current. Draws and paces nothing. |
| `src/emulator/protocol.ts` | The messages between the page and the worker. |
| `src/emulator/pacing.ts`, `geometry.ts` | The wall-clock pacer, and the screen and clock constants. |
| `src/emulator/frameRenderer.ts` | BGR555 frame to the worker's canvas, with WebGL2. |
| `src/emulator/shaders.ts`, `shaders/` | The renderer's GLSL, one file per stage, loaded with Vite's `?raw` imports. `shaders.ts` adds the `#define`s. |
| `src/emulator/audio.ts` | The AudioContext and its AudioWorkletNode, and the audio transport the worker uses. |
| `src/emulator/input.ts`, `buttons.ts` | Keyboard, gamepad and touch into one button mask. |
| `src/emulator/storage.ts` | IndexedDB library: each ROM stored with its battery save. |
| `src/emulator/zip.ts` | ZIP container parsing and CRC-32. |
| `src/styles/` | The stylesheet, one file per part of the screen. |
| `src/audio/` | The AudioWorklet processor, and the shared-memory ring it reads. |
| `src/App.tsx` | Which of the screens shows. |
| `src/GameSession.ts` | The game being played: starting, pausing and saving it, and the worker, audio and input it needs. A plain class the UI subscribes to. |
| `src/components/` | The library, the screen, the touch controls, and the sheets over them: the pause menu, the lab, About. |
| `src/settings.ts` | The picture's settings (blend, grid, color), kept in localStorage. |

**Pacing.** Emulation runs on wall-clock time, not on display refreshes,
except at 1x with sound on over the shared-memory ring (see Audio routes),
where the audio ring's fill sets the pace. On the wall-clock path each
animation frame converts the elapsed time into master clocks (4,194,304 a
second) and runs exactly that many, carrying the remainder forward. Speed is
then right at any refresh rate. The page's animation frames drive the core:
each one sends the worker a tick, and the worker runs the core up to that time.

**Audio routes.** The worker hands samples to the AudioWorklet over a
SharedArrayBuffer ring when the page is a secure context that can share memory.
That needs cross-origin isolation, which the Vite servers and the deployment
must provide with `Cross-Origin-Opener-Policy: same-origin` and
`Cross-Origin-Embedder-Policy: require-corp`. Without shared memory, the worker
posts packets to the worklet's own MessagePort, which runs through the browser's
audio stack and needs a longer prebuffer. With no AudioWorklet at all, as on an
insecure origin, the worker posts packets to the page, which plays them through
a ScriptProcessorNode on the main thread. That route stutters under load.

**Saves.** Battery RAM is written to IndexedDB, beside the ROM it belongs
to, every 30 seconds while the game runs, and when the page is hidden or
closed. An exported `.sav` is that RAM, followed by the clock's 48-byte footer on
a cartridge with one. It does not hold the save state, and an import deletes the
state, since a start would resume it over the imported save.
