/**
 * The application shell.
 *
 * Owns the three long-lived objects — the emulator, the audio controller and
 * the input manager — and wires them: input writes a mask, the mask reaches
 * the core, the core's frames reach the canvas, the core's samples reach the
 * audio context, and the core's cartridge RAM reaches IndexedDB.
 *
 * Three things worth knowing before changing this file:
 *
 *  1. An AudioContext can only start from a user gesture (iOS). That is why
 *     `AudioController.resume()` is awaited inside the ROM button's handler
 *     rather than from an effect.
 *  2. `visibilitychange` pauses the emulator: a backgrounded tab is
 *     throttled, so the loop would otherwise run flat out and the restored
 *     frame arrives minutes late.
 *  3. The battery save is flushed on `pagehide` as well as on a timer, so a
 *     player who closes the tab right after a save point does not lose it.
 */
import { useCallback, useEffect, useRef, useState } from "react";
import { AudioController } from "./emulator/audio";import type { ButtonMask } from "./emulator/buttons";
import type { Button } from "./emulator/buttons";
import { Emulator, type EmulatorStatus } from "./emulator/Emulator";
import { FrameRenderer } from "./emulator/frameRenderer";
import { InputManager } from "./emulator/input";
import {
  deleteState,
  loadState,
  romId,
  saveState,
  storageEstimate,
} from "./emulator/storage";
import { RomPicker } from "./components/RomPicker";
import { Screen } from "./components/Screen";
import { TouchControls } from "./components/TouchControls";
import { useFullscreen } from "./components/useFullscreen";

/** Persist the battery save this often, in milliseconds. */
const AUTOSAVE_MS = 30 * 1000;
/** Vibration at most this often, so a busy game cannot spam the motor. */
const RUMBLE_COOLDOWN_MS = 400;

export function App() {
  const rendererRef = useRef<FrameRenderer | null>(null);
  const emulatorRef = useRef<Emulator | null>(null);
  const audioRef = useRef<AudioController | null>(null);
  const inputRef = useRef<InputManager | null>(null);
  const unsubscribeRef = useRef<(() => void) | null>(null);
  const romKeyRef = useRef<string | null>(null);
  // The battery write count at the last save, or null before the first load.
  const flushedWritesRef = useRef<number | null>(null);
  const lastRumbleRef = useRef(0);

  const [status, setStatus] = useState<EmulatorStatus>("idle");
  const [error, setError] = useState<string | null>(null);
  const [booting, setBooting] = useState(false);
  const [title, setTitle] = useState<string | null>(null);
  const [muted, setMuted] = useState(false);
  const [paused, setPaused] = useState(false);
  const [fps, setFps] = useState(0);
  const [pads, setPads] = useState(0);
  const fullscreen = useFullscreen();
  const usage = useStorageEstimate();

  // The services are created lazily so the first render has something to
  // reference; both are plain objects with no side effects until used.
  if (!audioRef.current) audioRef.current = new AudioController();
  if (!inputRef.current) inputRef.current = new InputManager();

  /** Draw one frame on the GPU. The renderer exists while the canvas is mounted. */
  const drawFrame = useCallback((pixels: Uint16Array) => {
    rendererRef.current?.draw(pixels);
  }, []);

  // ---- ROM loading ---------------------------------------------------------

  const startRom = useCallback(
    async (name: string, bytes: Uint8Array) => {
      const audio = audioRef.current;
      const input = inputRef.current;
      if (!audio || !input) return;

      setError(null);
      setBooting(true);
      setTitle(name);
      try {
        // Resume audio before the first await: an iOS context must be
        // started from inside the gesture, and `await` breaks that chain.
        await audio.resume();

        emulatorRef.current?.dispose();
        unsubscribeRef.current?.();

        const next = await Emulator.create(bytes);

        // Restore the battery before the first frame, so the game opens on
        // the save it would have had on hardware.
        // Saves are keyed by the ROM's content hash. Saves from before that
        // were filed under the file name; move the one for this file across
        // the first time it is opened.
        const key = await romId(bytes);
        let stored = await loadState(key).catch(() => undefined);
        if (!stored) {
          const legacy = await loadState(name).catch(() => undefined);
          if (legacy) {
            stored = legacy;
            await saveState(key, new Uint8Array(legacy.battery)).catch(() => undefined);
            await deleteState(name).catch(() => undefined);
          }
        }
        if (stored) next.loadBattery(new Uint8Array(stored.battery));
        // The restored save is already stored, so it is the baseline.
        flushedWritesRef.current = next.batteryWrites();

        next.setFrameCallback(drawFrame);
        next.setAudioSink(audio);
        emulatorRef.current = next;
        romKeyRef.current = key;

        // One subscription, pushed into the core on every mask change: the
        // input manager is the only writer, so keyboard, gamepad and touch
        // cannot clobber each other's held buttons.
        unsubscribeRef.current = input.onChange((mask: ButtonMask) => {
          next.setMask(mask);
        });
        next.setMask(input.mask);

        next.start();
        setStatus(next.status);
        setPaused(false);
      } catch (cause) {
        setError(
          cause instanceof Error
            ? `Could not start ${name}: ${cause.message}`
            : String(cause),
        );
        setStatus("error");
        setTitle(null);
      } finally {
        setBooting(false);
      }
    },
    [drawFrame],
  );

  // ---- effects -------------------------------------------------------------

  useEffect(() => {
    const input = inputRef.current;
    if (!input) return undefined;
    const detach = input.attach();
    // The pad count comes from the input manager's own poll, so the indicator
    // reflects what the browser is actually reporting rather than a guess.
    const stopPads = input.onPadsChange(setPads);
    setPads(input.connectedPads);
    return () => {
      stopPads();
      detach();
    };
  }, []);

  useEffect(
    () => () => {
      unsubscribeRef.current?.();
      emulatorRef.current?.dispose();
      void audioRef.current?.dispose();
    },
    [],
  );

  // Rumble forwarding, throttled so a busy game cannot spam the motor.
  useEffect(() => {
    if (status !== "running" || paused) return;
    const id = window.setInterval(() => {
      if (!emulatorRef.current?.rumble) return;
      const now = Date.now();
      if (now - lastRumbleRef.current < RUMBLE_COOLDOWN_MS) return;
      lastRumbleRef.current = now;
      navigator.vibrate?.(60);
    }, 250);
    return () => window.clearInterval(id);
  }, [status, paused]);

  // Battery autosave. Only games with a battery produce anything, and a save
  // is written only when the game has changed its RAM since the last one. The
  // timer stops while paused, but the flush on hide and on unload always runs:
  // a hidden tab pauses the game, and closing it must not lose the last 30 s.
  const flushBattery = useCallback(() => {
    const emulator = emulatorRef.current;
    const key = romKeyRef.current;
    if (!emulator || !key) return;
    const writes = emulator.batteryWrites();
    if (writes === flushedWritesRef.current) return;
    const battery = emulator.saveBattery();
    if (battery.length > 0) {
      flushedWritesRef.current = writes;
      void saveState(key, battery);
    }
  }, []);

  useEffect(() => {
    if (status !== "running" || paused) return;
    const id = window.setInterval(flushBattery, AUTOSAVE_MS);
    return () => window.clearInterval(id);
  }, [status, paused, flushBattery]);

  useEffect(() => {
    const onHide = () => {
      if (document.visibilityState === "hidden") flushBattery();
    };
    window.addEventListener("pagehide", flushBattery);
    document.addEventListener("visibilitychange", onHide);
    return () => {
      window.removeEventListener("pagehide", flushBattery);
      document.removeEventListener("visibilitychange", onHide);
    };
  }, [flushBattery]);

  // Free the wasm engine when the app goes away. Starting another ROM
  // already disposes the old one; unmounting did not.
  useEffect(
    () => () => {
      emulatorRef.current?.dispose();
      emulatorRef.current = null;
    },
    [],
  );

  // Pause when the tab is hidden. The MBC3 real-time clock needs no help
  // here: the wasm layer reads the browser's wall clock itself, so it keeps
  // tracking real time across a suspension without any interval of ours.
  useEffect(() => {
    const onVisibility = () => {
      if (document.hidden) {
        emulatorRef.current?.pause();
        setPaused(true);
      }
    };
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, []);

  // Frame-rate readout. Measures the emulator's own frame counter against a
  // fresh window each interval: comparing against the *cumulative* elapsed
  // time instead makes the figure decay every second even at a steady speed.
  useEffect(() => {
    if (status !== "running" || paused) {
      setFps(0);
      return;
    }
    let previous = emulatorRef.current?.frameCount ?? 0;
    let windowStart = performance.now();
    const id = window.setInterval(() => {
      const total = emulatorRef.current?.frameCount ?? previous;
      const now = performance.now();
      const elapsed = now - windowStart;
      windowStart = now;
      if (elapsed <= 0) return;
      setFps(Math.round(((total - previous) / elapsed) * 1000));
      previous = total;
    }, 1000);
    return () => window.clearInterval(id);
  }, [status, paused]);

  // ---- render --------------------------------------------------------------

  const onCanvas = useCallback((canvas: HTMLCanvasElement | null) => {
    rendererRef.current?.dispose();
    rendererRef.current = null;
    if (!canvas) return;
    try {
      rendererRef.current = new FrameRenderer(canvas);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  }, []);

  const onPress = useCallback((button: Button, pressed: boolean) => {
    inputRef.current?.setTouch(button, pressed);
  }, []);

  const togglePause = useCallback(() => {
    const emulator = emulatorRef.current;
    if (!emulator) return;
    if (paused) {
      void audioRef.current?.resume();
      emulator.start();
      setPaused(false);
      setStatus("running");
    } else {
      emulator.pause();
      void audioRef.current?.suspend();
      setPaused(true);
      setStatus("paused");
    }
  }, [paused]);

  /** Advance exactly one emulated frame while paused. */
  const stepOnce = useCallback(() => {
    emulatorRef.current?.stepFrame();
  }, []);

  const toggleMute = useCallback(() => {
    const audio = audioRef.current;
    if (!audio) return;
    audio.setMuted(!audio.muted);
    setMuted(audio.muted);
  }, []);

  return (
    <div className="app">
      <header className="topbar">
        <h1>spelpojk</h1>
        {title && (
          <span className="pill rom-name" title={title}>
            {title}
          </span>
        )}
        <span className="spacer" />
        <span className="pill" data-state={status}>
          {status === "running" && !paused ? "playing" : status}
        </span>
        {status === "running" && fps > 0 && (
          <span className="pill fps" title="Emulated frames per second">
            {fps} fps
          </span>
        )}
        <button className="btn-ghost" onClick={toggleMute}>
          {muted ? "Unmute" : "Mute"}
        </button>
        {title && usage && usage.quota > 0 && (
          <span
            className="pill storage"
            title="ROMs and battery saves stored in this browser"
          >
            {(usage.usage / (1024 * 1024)).toFixed(1)} /{" "}
            {(usage.quota / (1024 * 1024)).toFixed(0)} MB
          </span>
        )}
        {title && (
          <button className="btn-ghost" onClick={togglePause}>
            {paused ? "Resume" : "Pause"}
          </button>
        )}
        {/* Gamepad indicator. Shows only when a controller is live, so the
            player knows their pad is driving the game rather than guessing. */}
        {title && pads > 0 && (
          <span className="pill pad" title={`${pads} gamepad connected`}>
            {pads > 1 ? `${pads} pads` : "pad"}
          </span>
        )}
        {/* Fullscreen. Hidden when a game is loading — it is a "watch the
            picture bigger" control, and the ROM picker is not a picture.
            The abbreviated form exists because the full label pushes the bar
            past the edge of a 360px phone: at 9 characters it is wider than
            Mute, Pause and the title together at that width. */}
        {title && fullscreen.supported && (
          <button
            className="btn-ghost btn-fullscreen"
            onClick={fullscreen.toggle}
            title="Fullscreen"
          >
            <span className="full-long">
              {fullscreen.state === "on" ? "Exit full" : "Fullscreen"}
            </span>
            <span className="full-short" aria-hidden="true">
              {fullscreen.state === "on" ? "⤡" : "⤢"}
            </span>
          </button>
        )}
      </header>

      <main className="stage">
        <Screen onCanvas={onCanvas} booting={booting} />
        {/* The controls live inside the stage, not beside it: they float over
            the bottom of the game, which is where the hands holding the phone
            already are, instead of taking a row of their own below the screen. */}
        <TouchControls onPress={onPress} visible={title !== null} />
        {!title && (
          <RomPicker
            onRom={(name, bytes) => void startRom(name, bytes)}
            onError={setError}
          />
        )}
        {paused && title && (
          <div className="overlay">
            <div>
              <h2>Paused</h2>
              {/* The topbar drops the ROM name on narrow screens, so this is
                  where it is stated while a game is loaded. */}
              <p>
                {title}
                {fps > 0 ? ` · ${fps} fps` : null}
              </p>
              <button className="btn-primary" onClick={togglePause}>
                Resume
              </button>
              <button className="btn-ghost" onClick={stepOnce}>
                Step frame
              </button>
            </div>
          </div>
        )}
        {error && (
          <div className="overlay">
            <div>
              <h2>Something went wrong</h2>
              <p className="error">{error}</p>
              <button className="btn-ghost" onClick={() => setError(null)}>
                Dismiss
              </button>
            </div>
          </div>
        )}
      </main>
    </div>
  );
}

/** Poll the storage estimate, for the footer's readout. */
function useStorageEstimate(): { usage: number; quota: number } | null {
  const [estimate, setEstimate] = useState<{
    usage: number;
    quota: number;
  } | null>(null);
  useEffect(() => {
    let live = true;
    const update = () => {
      storageEstimate().then((next) => {
        if (live) setEstimate(next);
      });
    };
    update();
    const id = window.setInterval(update, 5000);
    return () => {
      live = false;
      window.clearInterval(id);
    };
  }, []);
  return estimate;
}
