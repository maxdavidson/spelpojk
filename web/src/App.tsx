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
 *  1. An AudioContext can only start from a user gesture (iOS), and an `await`
 *     ends that gesture's chain. `startRom` therefore resumes audio before its
 *     first await of its own.
 *  2. Hiding the page pauses the emulator: a backgrounded tab is throttled, so
 *     the loop would otherwise run flat out and the restored frame would arrive
 *     minutes late.
 *  3. The battery save is flushed when the page is hidden, on `pagehide`, and
 *     on a timer, so a player who closes the tab right after a save point does
 *     not lose it.
 */
import { useCallback, useEffect, useRef, useState } from "react";
import { AudioController } from "./emulator/audio";
import type { Button, ButtonMask } from "./emulator/buttons";
import { Emulator, type EmulatorStatus } from "./emulator/Emulator";
import { FrameRenderer } from "./emulator/frameRenderer";
import { InputManager } from "./emulator/input";
import {
  deleteState,
  loadState,
  romId,
  saveState,
} from "./emulator/storage";
import { RomPicker } from "./components/RomPicker";
import { Screen } from "./components/Screen";
import { TouchControls } from "./components/TouchControls";
import { useFullscreen } from "./components/useFullscreen";

/** Persist the battery save this often, in milliseconds. */
const AUTOSAVE_MS = 30 * 1000;
/** Vibration at most this often, so a busy game cannot spam the motor. */
const RUMBLE_COOLDOWN_MS = 400;

/**
 * The battery save for a ROM, or undefined if it has none.
 *
 * Saves are keyed by the ROM's content hash. Saves from before that were filed
 * under the file name, so the first open moves one across. Errors propagate on
 * purpose: a save that cannot be read must stop the game from starting, or the
 * first flush would write a fresh save over the real one.
 */
async function loadSave(key: string, name: string): Promise<Uint8Array | undefined> {
  const stored = await loadState(key);
  if (stored) return new Uint8Array(stored.battery);
  const legacy = await loadState(name);
  if (!legacy) return undefined;
  await saveState(key, new Uint8Array(legacy.battery));
  // The copy under the hash is in place. A legacy row that cannot be deleted is
  // only clutter, so its failure does not block the game.
  await deleteState(name).catch(() => undefined);
  return new Uint8Array(legacy.battery);
}

export function App() {
  const rendererRef = useRef<FrameRenderer | null>(null);
  const emulatorRef = useRef<Emulator | null>(null);
  const unsubscribeRef = useRef<(() => void) | null>(null);
  const romKeyRef = useRef<string | null>(null);
  // The battery write count at the last save. Null after a failed save, so the
  // next flush writes again.
  const flushedWritesRef = useRef<number | null>(null);
  const lastRumbleRef = useRef(0);
  // Counts ROM starts. A start that is no longer the newest when one of its
  // awaits resolves stops there, so it cannot attach over a newer game.
  const romTicketRef = useRef(0);

  const [status, setStatus] = useState<EmulatorStatus>("idle");
  const [error, setError] = useState<string | null>(null);
  const [title, setTitle] = useState<string | null>(null);
  const [muted, setMuted] = useState(false);
  const [paused, setPaused] = useState(false);
  const [fps, setFps] = useState(0);
  const [pads, setPads] = useState(0);
  const [menuOpen, setMenuOpen] = useState(false);
  const fullscreen = useFullscreen();

  // Created once, on the first render. Both are plain objects with no side
  // effects until used.
  const [audio] = useState(() => new AudioController());
  const [input] = useState(() => new InputManager());

  /** Draw one frame on the GPU. The renderer exists while the canvas is mounted. */
  const drawFrame = useCallback((pixels: Uint16Array) => {
    rendererRef.current?.draw(pixels);
  }, []);

  // ---- persistence ---------------------------------------------------------

  /**
   * Write the battery save if the game has changed its RAM since the last
   * write. Only games with a battery produce anything. A failed write is
   * reported and retried by the next flush: a save that did not persist must
   * not be hidden from the player.
   */
  const flushBattery = useCallback(async () => {
    const emulator = emulatorRef.current;
    const key = romKeyRef.current;
    if (!emulator || !key) return;
    const writes = emulator.batteryWrites();
    if (writes === flushedWritesRef.current) return;
    const battery = emulator.saveBattery();
    if (battery.length === 0) return;
    flushedWritesRef.current = writes;
    try {
      await saveState(key, battery);
    } catch (cause) {
      flushedWritesRef.current = null;
      setError(
        `Could not save your progress: ${cause instanceof Error ? cause.message : String(cause)}`,
      );
    }
  }, []);

  /** Detach the running game from input and stop its frame loop. */
  const retireEmulator = useCallback(() => {
    unsubscribeRef.current?.();
    unsubscribeRef.current = null;
    emulatorRef.current?.dispose();
    emulatorRef.current = null;
    romKeyRef.current = null;
  }, []);

  // ---- ROM loading ---------------------------------------------------------

  const startRom = useCallback(
    async (name: string, bytes: Uint8Array) => {
      const ticket = ++romTicketRef.current;
      const isCurrent = () => ticket === romTicketRef.current;

      setError(null);
      setTitle(name);
      try {
        // Resume audio before the first await: an iOS context must be
        // started from inside the gesture, and `await` breaks that chain.
        await audio.resume();
        if (!isCurrent()) return;

        // The game being replaced is saved before it stops, and the new game's
        // save is read only after that write has been issued.
        await flushBattery();
        if (!isCurrent()) return;
        retireEmulator();

        const key = await romId(bytes);
        const battery = await loadSave(key, name);
        const next = await Emulator.create(bytes);
        if (!isCurrent()) {
          next.dispose();
          return;
        }

        // Restore the battery before the first frame, so the game opens on
        // the save it would have had on hardware.
        if (battery) next.loadBattery(battery);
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
        setStatus("running");
        setPaused(false);
      } catch (cause) {
        if (!isCurrent()) return;
        setError(
          cause instanceof Error
            ? `Could not start ${name}: ${cause.message}`
            : String(cause),
        );
        setStatus("error");
        setTitle(null);
      }
    },
    [audio, input, drawFrame, flushBattery, retireEmulator],
  );

  // ---- effects -------------------------------------------------------------

  useEffect(() => {
    const detach = input.attach();
    // The pad count comes from the input manager's own poll, so the indicator
    // reflects what the browser is actually reporting rather than a guess.
    const stopPads = input.onPadsChange(setPads);
    setPads(input.connectedPads);
    return () => {
      stopPads();
      detach();
    };
  }, [input]);

  // Teardown on unmount. Bumping the ticket keeps a ROM that is still loading
  // from attaching after this point.
  useEffect(
    () => () => {
      romTicketRef.current += 1;
      void flushBattery();
      retireEmulator();
      void audio
        .dispose()
        .catch((cause: unknown) => console.warn("audio did not close", cause));
    },
    [audio, flushBattery, retireEmulator],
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

  // Battery autosave. The timer stops while paused; the flush on hide and on
  // pagehide does not, since a hidden tab pauses the game and closing it must
  // not lose the last 30 s.
  useEffect(() => {
    if (status !== "running" || paused) return;
    const id = window.setInterval(flushBattery, AUTOSAVE_MS);
    return () => window.clearInterval(id);
  }, [status, paused, flushBattery]);

  // Hiding the page pauses the game and writes the battery. Pagehide writes it
  // too, for a tab closed without a visibility change first. The MBC3
  // real-time clock needs no help here: the wasm layer reads the browser's wall
  // clock itself, so it keeps tracking real time across a suspension without
  // any interval of ours.
  useEffect(() => {
    const onHidden = () => {
      if (!document.hidden) return;
      void flushBattery();
      emulatorRef.current?.pause();
      setPaused(true);
      setStatus((current) => (current === "running" ? "paused" : current));
    };
    window.addEventListener("pagehide", flushBattery);
    document.addEventListener("visibilitychange", onHidden);
    return () => {
      window.removeEventListener("pagehide", flushBattery);
      document.removeEventListener("visibilitychange", onHidden);
    };
  }, [flushBattery]);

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

  const onPress = useCallback(
    (button: Button, pressed: boolean) => {
      input.setTouch(button, pressed);
    },
    [input],
  );

  const togglePause = useCallback(() => {
    const emulator = emulatorRef.current;
    if (!emulator) return;
    if (paused) {
      void audio.resume();
      emulator.start();
      setPaused(false);
      setStatus("running");
      setMenuOpen(false);
    } else {
      emulator.pause();
      void audio.suspend();
      setPaused(true);
      setStatus("paused");
    }
  }, [audio, paused]);

  /** Advance exactly one emulated frame while paused. */
  const stepOnce = useCallback(() => {
    emulatorRef.current?.stepFrame();
  }, []);

  const toggleMute = useCallback(() => {
    audio.setMuted(!audio.muted);
    setMuted(audio.muted);
  }, [audio]);

  return (
    <div className="app">
      <main className="stage">
        <Screen onCanvas={onCanvas} />
        {title && (
          <>
            <TouchControls onPress={onPress} />
            <button
              className="menu-button"
              aria-label="Menu"
              aria-expanded={menuOpen}
              onClick={() => setMenuOpen((open) => !open)}
            >
              ☰
            </button>
          </>
        )}
        {!title && (
          <RomPicker
            onRom={(name, bytes) => void startRom(name, bytes)}
            onError={setError}
          />
        )}
        {title && (paused || menuOpen) && (
          <div className="overlay">
            <div>
              <h2>{title}</h2>
              <p>
                {paused ? "Paused" : "Playing"}
                {fps > 0 ? ` · ${fps} fps` : null}
                {pads > 0 ? " · gamepad connected" : null}
              </p>
              <div className="menu-actions">
                {paused ? (
                  <>
                    <button className="btn-primary" onClick={togglePause}>
                      Resume
                    </button>
                    <button className="btn-ghost" onClick={stepOnce}>
                      Step frame
                    </button>
                  </>
                ) : (
                  <>
                    <button
                      className="btn-primary"
                      onClick={() => setMenuOpen(false)}
                    >
                      Close
                    </button>
                    <button className="btn-ghost" onClick={togglePause}>
                      Pause
                    </button>
                  </>
                )}
                <button className="btn-ghost" onClick={toggleMute}>
                  {muted ? "Unmute" : "Mute"}
                </button>
                {fullscreen.supported && (
                  <button className="btn-ghost" onClick={fullscreen.toggle}>
                    {fullscreen.state === "on"
                      ? "Exit fullscreen"
                      : "Fullscreen"}
                  </button>
                )}
              </div>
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
