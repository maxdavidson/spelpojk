/**
 * The application shell.
 *
 * Owns the long-lived objects — the audio controller, the input manager and
 * the emulator host — and wires them. The core runs in a worker: input writes a
 * mask, the host relays it, the worker presents frames to the canvas and sends
 * samples to the audio transport, and the game's progress reaches IndexedDB
 * through the host. React only renders the UI, so a busy render cannot stall
 * the game.
 *
 * Things worth knowing before changing this file:
 *
 *  1. An AudioContext can only start from a user gesture (iOS), and an `await`
 *     ends that gesture's chain. The taps that start a game (the picker button,
 *     a library Play) call `audio.unlock()` before anything else, and `startRom`
 *     never waits for the context itself. A ROM read from a file takes longer
 *     than the gesture lasts, so a wait on audio here would hang the game.
 *  2. The canvas can be transferred to the worker only once, so the worker is
 *     created on the first ROM start and reused for every ROM after that, until
 *     it fails. A failed worker is replaced, with a new canvas, on the next start.
 *  3. The game is saved, its battery and its automatic save state together, on
 *     a timer, when the page is hidden or closed, when the game is left, and
 *     before another one starts. Each save is one snapshot, so the two never
 *     come from different moments.
 */
import { useCallback, useEffect, useRef, useState } from "react";
import {
  AudioController,
  type AudioState,
  type DeviceTiming,
} from "./emulator/audio";
import type { Button, ButtonMask } from "./emulator/buttons";
import { Emulator, type EmulatorStatus } from "./emulator/Emulator";
import { BLEND_MODES } from "./emulator/blend";
import { GRID_MODES } from "./emulator/grid";
import { getHistory, getStats, publishStats } from "./emulator/debugStore";
import type { LabApi } from "./emulator/lab";
import { InputManager } from "./emulator/input";
import type { AudioEndpoint } from "./emulator/protocol";
import {
  SPEEDS,
  speedChip,
  speedFactor,
  type Speed,
} from "./emulator/pacingModes";
import { Rumble } from "./haptics";
import {
  deleteProgress,
  loadProgress,
  romId,
  saveProgress,
  type StoredProgress,
} from "./emulator/storage";
import { frameThumbnail } from "./emulator/thumbnail";
import { formatSavedAt } from "./components/format";
import { RomPicker } from "./components/RomPicker";
import { Screen } from "./components/Screen";
import { DebugIcon, MenuIcon, SpeakerIcon } from "./components/icons";
import { DebugPanel } from "./components/DebugPanel";
import { LabSheet } from "./components/LabSheet";
import { TouchControls } from "./components/TouchControls";
import { useFullscreen } from "./components/useFullscreen";

/** Save the game this often while it runs, in milliseconds. */
const AUTOSAVE_MS = 30 * 1000;

function errorText(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause);
}

/**
 * The saved progress for a ROM, or undefined if it has none.
 *
 * Progress is keyed by the ROM's content hash. Battery saves from before that
 * were filed under the file name, so the first open moves one across. Errors
 * propagate on purpose: progress that cannot be read must stop the game from
 * starting, or the first save would write a fresh one over the real one.
 */
async function loadGameProgress(
  key: string,
  name: string,
): Promise<StoredProgress | undefined> {
  const stored = await loadProgress(key);
  if (stored) {
    return stored;
  }
  const legacy = await loadProgress(name);
  if (!legacy) {
    return undefined;
  }
  await saveProgress(key, new Uint8Array(legacy.battery));
  // The copy under the hash is in place. A legacy row that cannot be deleted is
  // only clutter, so its failure does not block the game.
  await deleteProgress(name).catch(() => undefined);
  return loadProgress(key);
}

export function App() {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  // The emulator host. Created on the first ROM start, then reused until the
  // worker fails: the worker and the canvas it owns live as long as it does.
  const hostRef = useRef<Emulator | null>(null);
  // The audio endpoint the worker reads from. The audio controller hands it out
  // once, so it is kept for a worker made after a failure. A port is not kept:
  // it is transferred to the worker that takes it.
  const audioEndpointRef = useRef<AudioEndpoint | null>(null);
  // The saves, queued: each one is committed after the one before it (see saveGame).
  const saveChainRef = useRef<Promise<void>>(Promise.resolve());
  const unsubscribeRef = useRef<(() => void) | null>(null);
  // The key of the ROM that is running, or null when none is.
  const romKeyRef = useRef<string | null>(null);
  // The bytes of the ROM that is running, for Reset, which boots it again.
  const romBytesRef = useRef<Uint8Array | null>(null);
  // Counts ROM starts. A start that is no longer the newest when one of its
  // awaits resolves stops there, so it cannot attach over a newer game.
  const romTicketRef = useRef(0);

  const [status, setStatus] = useState<EmulatorStatus>("idle");
  const [error, setError] = useState<string | null>(null);
  // A problem that does not stop the game, shown on the bar until it is tapped.
  const [notice, setNotice] = useState<string | null>(null);
  const [title, setTitle] = useState<string | null>(null);
  const [romKey, setRomKey] = useState<string | null>(null);
  // When the automatic save was taken, while the pause sheet is open.
  const [autoSavedAt, setAutoSavedAt] = useState<number | null>(null);
  const [muted, setMuted] = useState(false);
  const mutedRef = useRef(false);
  const [audioState, setAudioState] = useState<AudioState>("none");
  const [paused, setPaused] = useState(false);
  const [fps, setFps] = useState(0);
  // The lock, as the header shows it: "lock (60Hz)", "lock (30Hz)", "free", or a speed.
  const [chipText, setChipText] = useState("");
  const [device, setDevice] = useState<DeviceTiming | null>(null);
  // The audio lab, opened from the debug view.
  const [labOpen, setLabOpen] = useState(false);
  // Counts the audio context's state changes, for the lab's report.
  const stateChangesRef = useRef(0);
  // Whether the audio reaches the worker through the shared ring. Audio-paced mode needs it.
  const [audioRing, setAudioRing] = useState(true);
  const [pads, setPads] = useState(0);
  const [menuOpen, setMenuOpen] = useState(false);
  // The canvas is remounted when a worker fails, since a canvas can be transferred once.
  const [canvasKey, setCanvasKey] = useState(0);
  const fullscreen = useFullscreen();

  // Created once, on the first render. Both are plain objects with no side
  // effects until used.
  const [audio] = useState(() => new AudioController());
  useEffect(
    () =>
      audio.onStateChange(() => {
        stateChangesRef.current += 1;
      }),
    [audio],
  );
  const [input] = useState(() => new InputManager());
  const [rumble] = useState(() => new Rumble());
  // The debug view, shown from a tap on the frame rate.
  const [debugOn, setDebugOn] = useState(false);
  // The frame blend mode, for the pause sheet. A ref too, since a new emulator
  // reads it.
  // The index of 50/50 in BLEND_MODES: the default, since it removes the flicker
  // of sprites that blink every other frame.
  const [blendMode, setBlendMode] = useState(1);
  const blendRef = useRef(1);
  // The game's speed, picked in the debug view. A ref too, since a new emulator
  // reads it.
  const [speed, setSpeed] = useState<Speed>(1);
  const speedRef = useRef<Speed>(1);
  const cycleSpeed = useCallback(() => {
    const index = SPEEDS.indexOf(speedRef.current);
    const next = SPEEDS[(index + 1) % SPEEDS.length] ?? 1;
    speedRef.current = next;
    setSpeed(next);
    setChipText(
      speedChip(
        getStats()?.ticksPerFrame ?? 0,
        next,
        hostRef.current?.framesPerSecond ?? 0,
      ),
    );
    hostRef.current?.setClock(!mutedRef.current, speedFactor(next));
  }, []);
  const cycleBlend = useCallback(() => {
    const next = (blendRef.current + 1) % BLEND_MODES.length;
    blendRef.current = next;
    setBlendMode(next);
    hostRef.current?.setBlend(BLEND_MODES[next]?.weights ?? [1]);
  }, []);
  // The pixel grid, as the pause sheet's row sets it. A ref too, since a new
  // emulator reads it. On by default: the index of "on" in GRID_MODES.
  const [gridMode, setGridMode] = useState(1);
  const gridRef = useRef(1);
  const cycleGrid = useCallback(() => {
    const next = (gridRef.current + 1) % GRID_MODES.length;
    gridRef.current = next;
    setGridMode(next);
    const grid = GRID_MODES[next];
    hostRef.current?.setGrid(grid?.gap ?? 0, grid?.level ?? 1);
  }, []);
  // Color correction, as the pause sheet's row sets it: on by default. A ref
  // too, since a new emulator reads it.
  const [colorOn, setColorOn] = useState(true);
  const colorRef = useRef(true);
  const toggleColor = useCallback(() => {
    const next = !colorRef.current;
    colorRef.current = next;
    setColorOn(next);
    hostRef.current?.setColorCorrection(next);
  }, []);
  // V cycles the speed, B the frame blend and G the pixel grid. The chip shows
  // only while the game runs, so V waits for that; the blend and grid rows are in
  // the sheet, so B and G wait for a game to be loaded. Matched on `key`, so it is
  // the letter printed on the keyboard in use. Modified keys (Cmd+V paste) and
  // typing in a field are left alone.
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      const key = event.key?.toLowerCase();
      if (
        (key !== "v" && key !== "b" && key !== "g") ||
        event.repeat ||
        event.ctrlKey ||
        event.metaKey ||
        event.altKey
      ) {
        return;
      }
      const target = event.target;
      if (
        target instanceof HTMLElement &&
        (target.isContentEditable ||
          /^(INPUT|SELECT|TEXTAREA)$/.test(target.tagName))
      ) {
        return;
      }
      if (key === "v") {
        if (status === "running") {
          cycleSpeed();
        }
      } else if (title !== null) {
        if (key === "b") {
          cycleBlend();
        } else {
          cycleGrid();
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [cycleSpeed, cycleBlend, cycleGrid, status, title]);

  // ---- persistence ---------------------------------------------------------

  /**
   * Save the running game: its battery and its automatic save state, from one
   * snapshot. The key and the snapshot are asked for now, before any wait, so the
   * save is for the game that was running when it was asked for, even if that
   * game is retired straight after. The commits are queued, so each save lands
   * after the one before it and an older snapshot cannot overwrite a newer one.
   * A failed save is reported, and the saves after it still run.
   */
  const saveGame = useCallback((): Promise<void> => {
    const host = hostRef.current;
    const key = romKeyRef.current;
    if (!host || !key) {
      return saveChainRef.current;
    }
    const snapshot = host.snapshot();
    // A failure is handled when this save's turn comes, not before, so it is not
    // reported as an unhandled rejection in the meantime.
    snapshot.catch(() => undefined);
    const save = saveChainRef.current.then(async () => {
      try {
        const snap = await snapshot;
        // The library picture is optional: without it the save still goes ahead.
        const thumb = await frameThumbnail(snap.frame, snap.picture).catch(
          (cause: unknown) => {
            console.warn("picture not made for the library:", cause);
            return null;
          },
        );
        await saveProgress(key, snap.battery, { state: snap.state, thumb });
      } catch (cause) {
        setError(`Could not save your progress: ${errorText(cause)}`);
      }
    });
    saveChainRef.current = save;
    return save;
  }, []);

  /** Detach the running game from input and stop it. The worker stays up. */
  const retireGame = useCallback(() => {
    unsubscribeRef.current?.();
    unsubscribeRef.current = null;
    hostRef.current?.pause();
    hostRef.current?.setMask(0);
    rumble.set(false);
    romKeyRef.current = null;
  }, [rumble]);

  /**
   * Stop the game and its sound. The menu and the hidden-tab pause both use it,
   * so a paused game never keeps its sound running.
   */
  const pauseGame = useCallback(() => {
    hostRef.current?.pause();
    rumble.set(false);
    void audio.suspend();
    setPaused(true);
    setStatus((current) => (current === "running" ? "paused" : current));
  }, [audio, rumble]);

  // ---- ROM loading ---------------------------------------------------------

  const startRom = useCallback(
    async (name: string, bytes: Uint8Array) => {
      const ticket = ++romTicketRef.current;
      const isCurrent = () => ticket === romTicketRef.current;
      const reportFailure = (cause: unknown) => {
        setError(
          cause instanceof Error
            ? `Could not start ${name}: ${cause.message}`
            : String(cause),
        );
        setStatus("error");
        setTitle(null);
      };

      setError(null);
      setNotice(null);
      setTitle(name);
      try {
        // The graph is built here; the context was unlocked by the tap that
        // led to this call. Waiting for the graph does not wait on the gesture.
        audio.unlock();
        await audio.ready();
        if (!isCurrent()) {
          return;
        }

        // The game being replaced is saved before it stops.
        await saveGame();
        if (!isCurrent()) {
          return;
        }
        retireGame();

        const key = await romId(bytes);
        const progress = await loadGameProgress(key, name);
        if (!isCurrent()) {
          return;
        }

        let host = hostRef.current;
        if (!host) {
          const canvas = canvasRef.current;
          const endpoint = audioEndpointRef.current ?? audio.takeEndpoint();
          if (!canvas || !endpoint) {
            setError(
              canvas
                ? "The audio cannot be connected again. Reload the page to play."
                : "The screen is not ready",
            );
            setStatus("error");
            setTitle(null);
            return;
          }
          audioEndpointRef.current = endpoint.kind === "port" ? null : endpoint;
          host = Emulator.connect(canvas, endpoint, {
            onError: (message) => {
              // The worker is already terminated. Detach the game and forget the
              // worker and its canvas, so the next Play starts a new worker.
              retireGame();
              hostRef.current = null;
              setCanvasKey((key) => key + 1);
              setRomKey(null);
              setPaused(false);
              setMenuOpen(false);
              setError(message);
              setStatus("error");
              setTitle(null);
            },
            onAudio: (samples) => audio.feed(samples),
            onRumble: (on) => rumble.set(on),
            onStats: (stats) => publishStats(stats),
          });
          hostRef.current = host;
          host.setBlend(BLEND_MODES[blendRef.current]?.weights ?? [1]);
          const grid = GRID_MODES[gridRef.current];
          host.setGrid(grid?.gap ?? 0, grid?.level ?? 1);
          host.setColorCorrection(colorRef.current);
          host.setClock(!mutedRef.current, speedFactor(speedRef.current));
          host.setOutputRate(audio.sampleRate);
          setAudioRing(endpoint.kind === "sab");
        }

        // Boot the ROM with its battery, then resume the save state if there is
        // one. A state that will not load (another build, say) leaves the fresh
        // boot in place: the battery is kept either way.
        await host.load(
          bytes,
          progress ? new Uint8Array(progress.battery) : null,
        );
        if (!isCurrent()) {
          return;
        }
        if (progress?.slot0) {
          // The failure is kept, not thrown here: the React Compiler does not
          // optimise a component that throws inside try/catch.
          let failure: { cause: unknown } | null = null;
          try {
            await host.restore(new Uint8Array(progress.slot0.state));
          } catch (cause) {
            failure = { cause };
          }
          if (failure) {
            // A stopped worker cannot run the game, so the start fails with it.
            if (host.status === "error") {
              if (isCurrent()) {
                reportFailure(failure.cause);
              }
              return;
            }
            console.warn(
              "save state not restored, starting fresh:",
              failure.cause,
            );
            setNotice("Save state not restored");
          }
          if (!isCurrent()) {
            return;
          }
        }
        romKeyRef.current = key;
        romBytesRef.current = bytes;
        setRomKey(key);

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
        // The page may have been hidden while the game loaded, and only the change
        // to hidden pauses a game.
        if (document.hidden) {
          pauseGame();
        }
      } catch (cause) {
        if (!isCurrent()) {
          return;
        }
        reportFailure(cause);
      }
    },
    [audio, input, rumble, saveGame, retireGame, pauseGame],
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
  // from attaching after this point. The game is saved before the worker is
  // stopped, since the save asks the worker for the snapshot.
  useEffect(
    () => () => {
      romTicketRef.current += 1;
      void saveGame().finally(() => {
        retireGame();
        hostRef.current?.dispose();
        hostRef.current = null;
      });
      void audio
        .dispose()
        .catch((cause: unknown) => console.warn("audio did not close", cause));
    },
    [audio, saveGame, retireGame],
  );

  // Autosave. The timer stops while paused; the save on hide and on pagehide
  // does not, since a hidden tab pauses the game and closing it must not lose
  // the last 30 s.
  useEffect(() => {
    if (status !== "running" || paused) {
      return;
    }
    const id = window.setInterval(() => void saveGame(), AUTOSAVE_MS);
    return () => window.clearInterval(id);
  }, [status, paused, saveGame]);

  // Hiding the page pauses the game and saves it. Pagehide saves too, for a tab
  // closed without a visibility change first. The MBC3 real-time clock needs no
  // help here: the wasm layer reads the browser's wall clock itself, so it keeps
  // tracking real time across a suspension without any interval of ours.
  useEffect(() => {
    const onHidden = () => {
      if (!document.hidden) {
        return;
      }
      void saveGame();
      pauseGame();
    };
    const onPageHide = () => void saveGame();
    window.addEventListener("pagehide", onPageHide);
    document.addEventListener("visibilitychange", onHidden);
    return () => {
      window.removeEventListener("pagehide", onPageHide);
      document.removeEventListener("visibilitychange", onHidden);
    };
  }, [saveGame, pauseGame]);

  // The pause sheet reads the automatic save's time when it opens, so the
  // "Load" row shows the latest save.
  const sheetOpen = title !== null && (paused || menuOpen);
  useEffect(() => {
    if (!sheetOpen || romKey === null) {
      return;
    }
    let cancelled = false;
    void loadProgress(romKey)
      .then((stored) => {
        if (!cancelled) {
          setAutoSavedAt(stored?.slot0?.savedAt ?? null);
        }
      })
      .catch((cause: unknown) => {
        console.warn("auto save time not read:", cause);
      });
    return () => {
      cancelled = true;
      setAutoSavedAt(null);
    };
  }, [sheetOpen, romKey]);

  // Frame-rate readout, once a second, over the emulator's last few seconds of
  // frames: a single second is too coarse to tell 59.7 from 60.
  useEffect(() => {
    if (status !== "running" || paused) {
      setFps(0);
      setChipText("");
      setDevice(null);
      return;
    }
    // Show the chip at once, rather than a second from now.
    setChipText(
      speedChip(
        getStats()?.ticksPerFrame ?? 0,
        speedRef.current,
        hostRef.current?.framesPerSecond ?? 0,
      ),
    );
    const id = window.setInterval(() => {
      setFps(hostRef.current?.framesPerSecond ?? 0);
      setChipText(
        speedChip(
          getStats()?.ticksPerFrame ?? 0,
          speedRef.current,
          hostRef.current?.framesPerSecond ?? 0,
        ),
      );
      audio.sampleTiming();
      setDevice(audio.deviceTiming);
    }, 1000);
    return () => window.clearInterval(id);
  }, [status, paused, audio]);

  const labApi: LabApi = {
    setClock: (sound, speed) => hostRef.current?.setClock(sound, speed),
    setTuning: (target, timerMs) => hostRef.current?.setTuning(target, timerMs),
    setPresenter: (fromWorker) => hostRef.current?.setPresenter(fromWorker),
    stats: () => getStats(),
    framesPerSecond: () => hostRef.current?.framesPerSecond ?? 0,
    stateChanges: () => stateChangesRef.current,
    history: (key) => getHistory(key),
    device: () => audio.deviceTiming,
  };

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

  // Sound plays only at 1x: away from it the icon shows sound as off, without
  // changing the mute setting.
  const soundPaused = speed !== 1;
  const toggleMute = useCallback(() => {
    audio.setMuted(!audio.muted);
    setMuted(audio.muted);
    mutedRef.current = audio.muted;
    hostRef.current?.setClock(!audio.muted, speedFactor(speedRef.current));
  }, [audio]);

  /**
   * Restart the game as if the cartridge were power-cycled: the ROM boots
   * again, and the battery save is kept. The automatic save state is replaced
   * with the fresh boot at once, so the next launch starts from the title
   * screen rather than the state from before the reset.
   */
  const resetGame = useCallback(async () => {
    const host = hostRef.current;
    const rom = romBytesRef.current;
    const key = romKeyRef.current;
    if (!host || !rom || !key) {
      return;
    }
    // A tap, so the context may be restarted here, before the awaits below.
    audio.unlock();
    try {
      const { battery } = await host.snapshot();
      await host.load(rom, battery);
    } catch (cause) {
      setError(`Could not restart the game: ${errorText(cause)}`);
      return;
    }
    // The game may have been left while it loaded.
    if (romKeyRef.current !== key) {
      return;
    }
    host.start();
    setPaused(false);
    setStatus("running");
    setMenuOpen(false);
    void saveGame();
  }, [audio, saveGame]);

  /** Continue from the automatic save state, as it was at its last save. */
  const loadSlot = useCallback(async () => {
    // A tap, so the context may be restarted here, before the reads below.
    audio.unlock();
    const host = hostRef.current;
    const key = romKeyRef.current;
    if (!host || !key) {
      return;
    }
    // A flag, not a throw: the React Compiler does not optimise a component
    // that throws inside try/catch.
    let restored = false;
    try {
      const stored = await loadProgress(key);
      // The game may have been left while the state was read.
      if (romKeyRef.current !== key) {
        return;
      }
      if (stored?.slot0) {
        await host.restore(new Uint8Array(stored.slot0.state));
        restored = true;
      }
    } catch (cause) {
      setError(`Could not load the save state: ${errorText(cause)}`);
      return;
    }
    if (!restored) {
      setError("Could not load the save state: there is no save state yet");
      return;
    }
    resumeGame();
  }, [audio, resumeGame]);

  /**
   * Leave the game for the library. The game is saved first, and the library
   * opens only then, so its rows show the save that was just made.
   */
  const quitToLibrary = useCallback(async () => {
    romTicketRef.current += 1;
    // The save reads the ROM key and asks the worker for the snapshot before
    // this returns, so retiring the game right after it is safe.
    const saved = saveGame();
    retireGame();
    setMenuOpen(false);
    setFps(0);
    await saved;
    setRomKey(null);
    setPaused(false);
    setStatus("idle");
    setTitle(null);
  }, [saveGame, retireGame]);

  return (
    <main className="app">
      <Screen key={canvasKey} onCanvas={onCanvas} />
      {title && (
        <>
          <header className="bar">
            <button
              className="icon-button menu-button"
              aria-label="Menu"
              aria-expanded={menuOpen}
              onClick={openMenu}
            >
              <MenuIcon />
            </button>
            <div className="bar-status">
              {status === "running" && notice && (
                <button className="chip" onClick={() => setNotice(null)}>
                  {notice}
                </button>
              )}
              {status === "running" && audioState !== "running" && (
                <button className="chip" onClick={() => audio.unlock()}>
                  Tap for sound
                </button>
              )}
              {status === "running" && (
                <button
                  className="readout-chip"
                  aria-label="Speed: tap to change"
                  onClick={cycleSpeed}
                >
                  {chipText}
                </button>
              )}
              <button
                className={
                  soundPaused && !muted
                    ? "icon-button implicit-off"
                    : "icon-button"
                }
                disabled={soundPaused}
                aria-label={muted ? "Unmute" : "Mute"}
                title={
                  soundPaused && !muted
                    ? "Sound is off at this speed"
                    : undefined
                }
                onClick={toggleMute}
              >
                <SpeakerIcon muted={muted || soundPaused} />
              </button>
              {status === "running" && (
                <button
                  className={debugOn ? "icon-button active" : "icon-button"}
                  aria-label={
                    debugOn ? "Close the debug view" : "Open the debug view"
                  }
                  aria-pressed={debugOn}
                  onClick={() => setDebugOn((on) => !on)}
                >
                  <DebugIcon />
                </button>
              )}
            </div>
          </header>
          <TouchControls onPress={onPress} input={input} />
          {debugOn && (
            <DebugPanel
              speed={speed}
              onCycleSpeed={cycleSpeed}
              framesPerSecond={fps}
              device={device}
              onOpenLab={() => setLabOpen(true)}
            />
          )}
          {labOpen && (
            <LabSheet
              api={labApi}
              route={audioRing ? "shared ring" : "port or page"}
              sound={!muted}
              speed={speed}
              onClose={() => setLabOpen(false)}
            />
          )}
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
              {autoSavedAt !== null && (
                <button className="btn-row" onClick={() => void loadSlot()}>
                  Load auto save · {formatSavedAt(autoSavedAt)}
                </button>
              )}
              <button className="btn-row" onClick={() => void resetGame()}>
                Reset
              </button>
              <button className="btn-row" onClick={cycleBlend}>
                Frame blend: {BLEND_MODES[blendMode]?.label}
              </button>
              <button className="btn-row" onClick={cycleGrid}>
                Pixel grid: {GRID_MODES[gridMode]?.label}
              </button>
              <button className="btn-row" onClick={toggleColor}>
                Color correction: {colorOn ? "on" : "off"}
              </button>
              {fullscreen.supported && (
                <button className="btn-row" onClick={fullscreen.toggle}>
                  {fullscreen.state === "on" ? "Exit fullscreen" : "Fullscreen"}
                </button>
              )}
              <button
                className="btn-row btn-danger"
                onClick={() => void quitToLibrary()}
              >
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
