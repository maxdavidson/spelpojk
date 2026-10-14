# spelpojk-play

Desktop player for the core: a `winit` window drawn with `pixels`, audio
through `cpal`.

```sh
cargo run --release -p spelpojk-play -- path/to/game.gb
```

| Key | Action |
|---|---|
| Arrows | D-pad |
| X / Z | A / B |
| Enter / Space | Start / Select |
| P | Pause (audio mutes) |
| V | Turbo: uncapped, no vsync |
| Q, Esc, Ctrl-C | Quit |

Pacing follows the audio device: the loop runs emulation until the audio
backlog reaches its target, so speed tracks the sound card's clock rather
than the display's refresh rate.

The battery file is `<rom>.sav` beside the ROM. It is loaded at start,
rewritten every 30 seconds while cartridge RAM changes, and written on exit.
The MBC3 clock reads the OS wall clock (`platform.rs`).

| File | Contents |
|---|---|
| `main.rs` | Window, input, frame loop |
| `audio.rs` | `cpal` output stream and the sample ring |
| `video.rs` | BGR555 to RGBA for `pixels` |
| `platform.rs` | OS clock and battery-file persistence |
