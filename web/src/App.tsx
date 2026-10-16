/**
 * The application shell.
 *
 * Owns the long-lived objects — the audio controller, the input manager and
 * the emulator host — and wires them. The core runs in a worker: input writes a
 * mask, the host relays it, the worker presents frames to the canvas and sends
 * samples to the audio transport, and the core's cartridge RAM reaches
 * IndexedDB through the host. React only renders the UI, so a busy render
 * cannot stall the game.
 *
 * Things worth knowing before changing this file:
 *
 *  1. An AudioContext can only start from a user gesture (iOS), and an `await`
 *     ends that gesture's chain. The taps that start a game (the picker button,
 *     a library Play) call `audio.unlock()` before anything else, and `startRom`
 *     never waits for the context itself. A ROM read from a file takes longer
 *     than the gesture lasts, so a wait on audio here would hang the game.
 *  2. The canvas can be transferred to the worker only once, so the worker is
 *     created on the first ROM start and reused for every ROM after that.
 *  3. Hiding the page pauses the emulator. The battery save is flushed when
 *     the page is hidden, on `pagehide`, and on a timer, so a player who closes
 *     the tab right after a save point does not lose it.
 */
import { useCallback, useEffect, useRef, useState } from "react";
import { AudioController, type AudioState } from "./emulator/audio";
import type { Button, ButtonMask } from "./emulator/buttons";
import { Emulator, type EmulatorStatus } from "./emulator/Emulator";
import { InputManager } from "./emulator/input";
import { deleteState, loadState, romId, saveState } from "./emulator/storage";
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
async function loadSave(
  key: string,
  name: string,
): Promise<Uint8Array | undefined> {
  const stored = await loadState(key);
  if (stored) {
    return new Uint8Array(stored.battery);
  }
  const legacy = await loadState(name);
  if (!legacy) {
    return undefined;
  }
  await saveState(key, new Uint8Array(legacy.battery));
  // The copy under the hash is in place. A legacy row that cannot be deleted is
  // only clutter, so its failure does not block the game.
  await deleteState(name).catch(() => undefined);
  return new Uint8Array(legacy.battery);
}

export function App() {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  // The emulator host. Created on the first ROM start, then reused: the worker
  // and the canvas it owns live as long as the page does.
  const hostRef = useRef<Emulator | null>(null);
  const unsubscribeRef = useRef<(() => void) | null>(null);
  // The key of the ROM that is running, or null when none is.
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
  const [audioState, setAudioState] = useState<AudioState>("none");
  const [paused, setPaused] = useState(false);
  const [fps, setFps] = useState(0);
  const [pads, setPads] = useState(0);
  const [menuOpen, setMenuOpen] = useState(false);
  const fullscreen = useFullscreen();

  // Created once, on the first render. Both are plain objects with no side
  // effects until used.
  const [audio] = useState(() => new AudioController());
  const [input] = useState(() => new InputManager());

  // ---- persistence ---------------------------------------------------------

  /**
   * Write the battery save if the game has changed its RAM since the last
   * write. Only games with a battery produce anything. A failed write is
   * reported and retried by the next flush: a save that did not persist must
   * not be hidden from the player.
   */
  const flushBattery = useCallback(async () => {
    const host = hostRef.current;
    const key = romKeyRef.current;
    if (!host || !key) {
      return;
    }
    const writes = host.batteryWrites();
    if (writes === flushedWritesRef.current) {
      return;
    }
    let battery: Uint8Array;
    try {
      battery = await host.saveBattery();
    } catch (cause) {
      flushedWritesRef.current = null;
      setError(
        `Could not read your progress: ${cause instanceof Error ? cause.message : String(cause)}`,
      );
      return;
    }
    if (battery.length === 0) {
      return;
    }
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

  /** Detach the running game from input and stop it. The worker stays up. */
  const retireGame = useCallback(() => {
    unsubscribeRef.current?.();
    unsubscribeRef.current = null;
    hostRef.current?.pause();
    hostRef.current?.setMask(0);
    romKeyRef.current = null;
  }, []);

  /**
   * Stop the game and its sound. The menu and the hidden-tab pause both use it,
   * so a paused game never keeps its sound running.
   */
  const pauseGame = useCallback(() => {
    hostRef.current?.pause();
    void audio.suspend();
    setPaused(true);
    setStatus((current) => (current === "running" ? "paused" : current));
  }, [audio]);

  // ---- ROM loading ---------------------------------------------------------

  const startRom = useCallback(
    async (name: string, bytes: Uint8Array) => {
      const ticket = ++romTicketRef.current;
      const isCurrent = () => ticket === romTicketRef.current;

      setError(null);
      setTitle(name);
      try {
        // The graph is built here; the context was unlocked by the tap that
        // led to this call. Waiting for the graph does not wait on the gesture.
        audio.unlock();
        await audio.ready();
        if (!isCurrent()) {
          return;
        }

        // The game being replaced is saved before it stops, and the new game's
        // save is read only after that write has been issued.
        await flushBattery();
        if (!isCurrent()) {
          return;
        }
        retireGame();

        const key = await romId(bytes);
        const battery = await loadSave(key, name);
        if (!isCurrent()) {
          return;
        }

        let host = hostRef.current;
        if (!host) {
          const canvas = canvasRef.current;
          const endpoint = audio.takeEndpoint();
          if (!canvas || !endpoint) {
            setError("The screen or the audio is not ready");
            setStatus("error");
            setTitle(null);
            return;
          }
          host = Emulator.connect(canvas, endpoint, {
            onError: (message) => {
              setError(message);
              setStatus("error");
              setTitle(null);
            },
            onAudio: (samples) => audio.feed(samples),
          });
          hostRef.current = host;
        }

        // The worker replaces its game and reports the battery write count
        // before it acknowledges the load, so the restored save is the baseline.
        await host.load(bytes, battery ?? null);
        if (!isCurrent()) {
          return;
        }
        flushedWritesRef.current = host.batteryWrites();
        romKeyRef.current = key;

        // One subscription, pushed into the core on every mask change: the
        // input manager is the only writer, so keyboard, gamepad and touch
        // cannot clobber each other's held buttons.
        const current = host;
        unsubscribeRef.current = input.onChange((mask: ButtonMask) => {
          current.setMask(mask);
        });
        current.setMask(input.mask);

        current.start();
        setStatus("running");
        setPaused(false);
      } catch (cause) {
        if (!isCurrent()) {
          return;
        }
        setError(
          cause instanceof Error
            ? `Could not start ${name}: ${cause.message}`
            : String(cause),
        );
        setStatus("error");
        setTitle(null);
      }
    },
    [audio, input, flushBattery, retireGame],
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

  // The context can stop without a tap (a call, a lock screen, an iOS audio
  // interruption), and then it only restarts from a tap. The state drives the
  // "Tap for sound" chip.
  useEffect(() => {
    setAudioState(audio.state);
    return audio.onStateChange(setAudioState);
  }, [audio]);

  // Teardown on unmount. Bumping the ticket keeps a ROM that is still loading
  // from attaching after this point. The battery is flushed before the worker
  // is stopped, since the flush asks the worker for it.
  useEffect(
    () => () => {
      romTicketRef.current += 1;
      void flushBattery().finally(() => {
        retireGame();
        hostRef.current?.dispose();
        hostRef.current = null;
      });
      void audio
        .dispose()
        .catch((cause: unknown) => console.warn("audio did not close", cause));
    },
    [audio, flushBattery, retireGame],
  );

  // Rumble forwarding, throttled so a busy game cannot spam the motor.
  useEffect(() => {
    if (status !== "running" || paused) {
      return;
    }
    const id = window.setInterval(() => {
      if (!hostRef.current?.rumble) {
        return;
      }
      const now = Date.now();
      if (now - lastRumbleRef.current < RUMBLE_COOLDOWN_MS) {
        return;
      }
      lastRumbleRef.current = now;
      navigator.vibrate?.(60);
    }, 250);
    return () => window.clearInterval(id);
  }, [status, paused]);

  // Battery autosave. The timer stops while paused; the flush on hide and on
  // pagehide does not, since a hidden tab pauses the game and closing it must
  // not lose the last 30 s.
  useEffect(() => {
    if (status !== "running" || paused) {
      return;
    }
    const id = window.setInterval(() => void flushBattery(), AUTOSAVE_MS);
    return () => window.clearInterval(id);
  }, [status, paused, flushBattery]);

  // Hiding the page pauses the game and writes the battery. Pagehide writes it
  // too, for a tab closed without a visibility change first. The MBC3
  // real-time clock needs no help here: the wasm layer reads the browser's wall
  // clock itself, so it keeps tracking real time across a suspension without
  // any interval of ours.
  useEffect(() => {
    const onHidden = () => {
      if (!document.hidden) {
        return;
      }
      void flushBattery();
      pauseGame();
    };
    const onPageHide = () => void flushBattery();
    window.addEventListener("pagehide", onPageHide);
    document.addEventListener("visibilitychange", onHidden);
    return () => {
      window.removeEventListener("pagehide", onPageHide);
      document.removeEventListener("visibilitychange", onHidden);
    };
  }, [flushBattery, pauseGame]);

  // Frame-rate readout. Measures the emulator's own frame counter against a
  // fresh window each interval: comparing against the *cumulative* elapsed
  // time instead makes the figure decay every second even at a steady speed.
  useEffect(() => {
    if (status !== "running" || paused) {
      setFps(0);
      return;
    }
    let previous = hostRef.current?.frameCount ?? 0;
    let windowStart = performance.now();
    const id = window.setInterval(() => {
      const total = hostRef.current?.frameCount ?? previous;
      const now = performance.now();
      const elapsed = now - windowStart;
      windowStart = now;
      if (elapsed <= 0) {
        return;
      }
      setFps(Math.round(((total - previous) / elapsed) * 1000));
      previous = total;
    }, 1000);
    return () => window.clearInterval(id);
  }, [status, paused]);

  // ---- render --------------------------------------------------------------

  // The canvas is only remembered here. It is handed to the worker, which owns
  // it from then on, when the first ROM starts.
  const onCanvas = useCallback((canvas: HTMLCanvasElement | null) => {
    canvasRef.current = canvas;
  }, []);

  const onPress = useCallback(
    (button: Button, pressed: boolean) => {
      input.setTouch(button, pressed);
    },
    [input],
  );

  const resumeGame = useCallback(() => {
    const host = hostRef.current;
    if (!host || !romKeyRef.current) {
      return;
    }
    // A tap, so the context may be restarted here.
    audio.unlock();
    host.start();
    setPaused(false);
    setStatus("running");
    setMenuOpen(false);
  }, [audio]);

  /** Opening the menu pauses the game, so nothing runs behind it. */
  const openMenu = useCallback(() => {
    if (!romKeyRef.current) {
      return;
    }
    pauseGame();
    setMenuOpen(true);
  }, [pauseGame]);

  /** Advance exactly one emulated frame while paused. */
  const stepOnce = useCallback(() => {
    hostRef.current?.stepFrame();
  }, []);

  const toggleMute = useCallback(() => {
    audio.setMuted(!audio.muted);
    setMuted(audio.muted);
  }, [audio]);

  /**
   * Leave the game for the library. The battery is written first, and the
   * worker keeps its last frame behind the library overlay.
   */
  const quitToLibrary = useCallback(() => {
    romTicketRef.current += 1;
    // The flush reads the ROM key and asks the worker for the save before this
    // returns, so retiring the game right after it is safe.
    void flushBattery();
    retireGame();
    setMenuOpen(false);
    setPaused(false);
    setFps(0);
    setStatus("idle");
    setTitle(null);
  }, [flushBattery, retireGame]);

  return (
    <main className="app">
      <Screen onCanvas={onCanvas} />
      {title && (
        <>
          <header className="bar">
            <button
              className="menu-button"
              aria-label="Menu"
              aria-expanded={menuOpen}
              onClick={openMenu}
            >
              ☰
            </button>
            <div className="bar-status">
              {status === "running" && muted && (
                <button className="chip" onClick={toggleMute}>
                  Muted · tap to unmute
                </button>
              )}
              {status === "running" && audioState !== "running" && (
                <button className="chip" onClick={() => audio.unlock()}>
                  Tap for sound
                </button>
              )}
              {status === "running" && fps > 0 && (
                <span className="fps" aria-label="Frame rate">
                  {fps} fps
                </span>
              )}
            </div>
          </header>
          <TouchControls onPress={onPress} />
        </>
      )}
      {!title && (
        <RomPicker
          onGesture={() => audio.unlock()}
          onRom={(name, bytes) => void startRom(name, bytes)}
          onError={setError}
        />
      )}
      {title && (paused || menuOpen) && (
        <div className="overlay">
          <div className="sheet">
            <h2>{title}</h2>
            <p className="status">
              Paused
              {pads > 0 ? " · controller connected" : null}
            </p>
            <div className="menu-list">
              <button className="btn-primary" onClick={resumeGame}>
                Resume
              </button>
              <button className="btn-row" onClick={stepOnce}>
                Step one frame
              </button>
              <button className="btn-row" onClick={toggleMute}>
                {muted ? "Unmute" : "Mute"}
              </button>
              {fullscreen.supported && (
                <button className="btn-row" onClick={fullscreen.toggle}>
                  {fullscreen.state === "on" ? "Exit fullscreen" : "Fullscreen"}
                </button>
              )}
              <button className="btn-row btn-danger" onClick={quitToLibrary}>
                Quit to library
              </button>
            </div>
          </div>
        </div>
      )}
      {error && (
        <div className="overlay">
          <div className="sheet">
            <h2>Something went wrong</h2>
            <p className="error">{error}</p>
            <div className="menu-list">
              <button className="btn-row" onClick={() => setError(null)}>
                Dismiss
              </button>
            </div>
          </div>
        </div>
      )}
    </main>
  );
}
