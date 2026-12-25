/**
 * The game that is being played, and everything it needs: the emulator host, the
 * audio, the input, the rumble motor and the saves.
 *
 * This is a plain class, not React state. Its work is a sequence of waits that
 * must see the values of the moment, not of a render. The UI reads `state`, an
 * object that is replaced on every change (see `useGameSession`), and calls the
 * methods.
 *
 * Things worth knowing before changing this file:
 *
 *  1. An AudioContext can only start from a user gesture (iOS), and an `await`
 *     ends that gesture's chain. The taps that start a game (the picker button,
 *     a library Play) call `unlockAudio()` before anything else, and `open`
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
import {
  AudioController,
  type AudioState,
  type DeviceTiming,
} from "./emulator/audio";
import { BLEND_MODES } from "./emulator/blend";
import { getHistory, getStats, publishStats } from "./emulator/debugStore";
import { Emulator } from "./emulator/Emulator";
import { InputManager } from "./emulator/input";
import type { LabApi } from "./emulator/lab";
import { SPEEDS, speedFactor, type Speed } from "./emulator/pacingModes";
import type { AudioEndpoint } from "./emulator/protocol";
import {
  loadGameProgress,
  loadProgress,
  romId,
  saveProgress,
} from "./emulator/storage";
import { frameThumbnail } from "./emulator/thumbnail";
import { Rumble } from "./haptics";
import {
  applyPictureSettings,
  loadPictureSettings,
  savePictureSettings,
  type PictureSettings,
} from "./settings";

/** Save the game this often while it runs, in milliseconds. */
const AUTOSAVE_MS = 30 * 1000;
/** Sample the audio clock this often while a game runs, in milliseconds. */
const TIMING_MS = 1000;

/**
 * Where the player is: choosing a game, waiting for one to start, playing it, or
 * in its pause menu.
 */
export type Phase = "library" | "loading" | "running" | "paused";

export interface SessionState {
  readonly phase: Phase;
  /** The game's file name, or null in the library. */
  readonly title: string | null;
  /** A failure, shown over everything until it is dismissed. */
  readonly error: string | null;
  /** A problem that does not stop the game, shown on the bar until it is tapped. */
  readonly notice: string | null;
  /** When the automatic save was made, read each time the game pauses. */
  readonly autoSavedAt: number | null;
  readonly muted: boolean;
  readonly audioState: AudioState;
  /** Whether the audio reaches the worker through the shared ring. */
  readonly audioRing: boolean;
  readonly speed: Speed;
  readonly picture: PictureSettings;
  /** How many gamepads are connected. */
  readonly pads: number;
  /** Changes when the canvas has to be a new element, after a worker failed. */
  readonly canvasKey: number;
}

/** The game that is loaded. */
interface Game {
  /** The key its progress is stored under. */
  readonly key: string;
  /** The ROM, for Reset, which boots it again. */
  readonly rom: Uint8Array;
  /** Detaches it from the input. */
  readonly detachInput: () => void;
}

function errorText(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause);
}

export class GameSession {
  readonly input = new InputManager();
  readonly #audio = new AudioController();
  readonly #rumble = new Rumble();

  #state: SessionState = {
    phase: "library",
    title: null,
    error: null,
    notice: null,
    autoSavedAt: null,
    muted: false,
    audioState: "none",
    audioRing: true,
    speed: 1,
    picture: loadPictureSettings(),
    pads: 0,
    canvasKey: 0,
  };
  readonly #listeners = new Set<() => void>();

  #canvas: HTMLCanvasElement | null = null;
  /** The emulator host, from the first ROM start until its worker fails. */
  #host: Emulator | null = null;
  #game: Game | null = null;
  /**
   * The audio endpoint the worker reads from. The audio controller hands it out
   * once, so it is kept for a worker made after a failure. A port is not kept: it
   * is transferred to the worker that takes it.
   */
  #endpoint: AudioEndpoint | null = null;
  /** The saves, queued: each one is committed after the one before it. */
  #saves: Promise<void> = Promise.resolve();
  /**
   * Counts ROM starts. A start that is no longer the newest when one of its waits
   * ends stops there, so it cannot attach over a newer game.
   */
  #ticket = 0;
  /** The timers that run while the game does. */
  #timers: number[] = [];
  /** Counts the audio context's state changes, for the lab's report. */
  #audioStateChanges = 0;

  // ---- the UI's view ---------------------------------------------------------

  readonly getState = (): SessionState => this.#state;

  readonly subscribe = (listener: () => void): (() => void) => {
    this.#listeners.add(listener);
    return () => {
      this.#listeners.delete(listener);
    };
  };

  readonly framesPerSecond = (): number => this.#host?.framesPerSecond ?? 0;

  readonly deviceTiming = (): DeviceTiming => this.#audio.deviceTiming;

  /** What the audio lab drives. */
  readonly lab: LabApi = {
    setClock: (sound, speed) => this.#host?.setClock(sound, speed),
    setTuning: (target, timerMs) => this.#host?.setTuning(target, timerMs),
    setPresenter: (choice) => this.#host?.setPresenter(choice),
    stats: getStats,
    framesPerSecond: this.framesPerSecond,
    stateChanges: () => this.#audioStateChanges,
    history: getHistory,
    device: this.deviceTiming,
  };

  #set(change: Partial<SessionState>): void {
    this.#state = { ...this.#state, ...change };
    for (const listener of this.#listeners) {
      listener();
    }
  }

  // ---- lifetime --------------------------------------------------------------

  /** Listen to the page and the devices. Returns the way to stop, for unmount. */
  readonly attach = (): (() => void) => {
    const detachInput = this.input.attach();
    // The pad count comes from the input manager's own poll, so it is what the
    // browser is actually reporting rather than a guess.
    const stopPads = this.input.onPadsChange((pads) => this.#set({ pads }));
    // The context can stop without a tap (a call, a lock screen, an iOS audio
    // interruption), and then it only restarts from a tap.
    const stopAudio = this.#audio.onStateChange((audioState) => {
      this.#audioStateChanges += 1;
      this.#set({ audioState });
    });
    this.#set({
      pads: this.input.connectedPads,
      audioState: this.#audio.state,
    });

    // Hiding the page pauses the game and saves it. Pagehide saves too, for a tab
    // closed without a visibility change first. The MBC3 real-time clock needs no
    // help here: the wasm layer reads the browser's wall clock itself, so it
    // keeps tracking real time across a suspension.
    const onVisibility = () => {
      if (document.hidden) {
        void this.#save();
        this.pause();
      }
    };
    const onPageHide = () => void this.#save();
    document.addEventListener("visibilitychange", onVisibility);
    window.addEventListener("pagehide", onPageHide);

    return () => {
      document.removeEventListener("visibilitychange", onVisibility);
      window.removeEventListener("pagehide", onPageHide);
      stopAudio();
      stopPads();
      detachInput();
      this.#stopTimers();
      // A ROM that is still loading must not attach after this point.
      this.#ticket += 1;
      // The game is saved before the worker is stopped, since the save asks the
      // worker for the snapshot.
      void this.#save().finally(() => {
        this.#retire();
        this.#host?.dispose();
        this.#host = null;
      });
      void this.#audio
        .dispose()
        .catch((cause: unknown) => console.warn("audio did not close", cause));
    };
  };

  /**
   * The canvas is only remembered here. It is handed to the worker, which owns it
   * from then on, when the first ROM starts.
   */
  readonly setCanvas = (canvas: HTMLCanvasElement | null): void => {
    this.#canvas = canvas;
  };

  // ---- playing ---------------------------------------------------------------

  /** Start a ROM, resuming its automatic save if it has one. */
  readonly open = async (name: string, rom: Uint8Array): Promise<void> => {
    this.#ticket += 1;
    const ticket = this.#ticket;
    this.#set({ phase: "loading", title: name, error: null, notice: null });
    try {
      await this.#start(name, rom, () => ticket === this.#ticket);
    } catch (cause) {
      if (ticket === this.#ticket) {
        this.#leave(`Could not start ${name}: ${errorText(cause)}`);
      }
    }
  };

  async #start(
    name: string,
    rom: Uint8Array,
    isCurrent: () => boolean,
  ): Promise<void> {
    // The graph is built here; the context was unlocked by the tap that led to
    // this call. Waiting for the graph does not wait on the gesture.
    this.#audio.unlock();
    await this.#audio.ready();
    if (!isCurrent()) {
      return;
    }
    // The game being replaced is saved before it stops.
    await this.#save();
    if (!isCurrent()) {
      return;
    }
    this.#retire();

    const key = await romId(rom);
    const progress = await loadGameProgress(key, name);
    if (!isCurrent()) {
      return;
    }

    // Boot the ROM with its battery, then resume the save state if there is one.
    const host = this.#connect();
    await host.load(rom, progress ? new Uint8Array(progress.battery) : null);
    if (!isCurrent()) {
      return;
    }
    if (progress?.slot0) {
      try {
        await host.restore(new Uint8Array(progress.slot0.state));
      } catch (cause) {
        // A stopped worker cannot run the game, so the start fails with it. Any
        // other state that will not load (from another build, say) leaves the
        // fresh boot in place, with its battery.
        if (host.status === "error") {
          throw cause;
        }
        console.warn("save state not restored, starting fresh:", cause);
        if (isCurrent()) {
          this.#set({ notice: "Save state not restored" });
        }
      }
      if (!isCurrent()) {
        return;
      }
    }

    // One subscription, pushed into the core on every mask change: the input
    // manager is the only writer, so keyboard, gamepad and touch cannot clobber
    // each other's held buttons.
    const detachInput = this.input.onChange((mask) => host.setMask(mask));
    host.setMask(this.input.mask);
    this.#game = { key, rom, detachInput };
    this.#run(host);
    // The page may have been hidden while the game loaded, and only the change to
    // hidden pauses a game.
    if (document.hidden) {
      this.pause();
    }
  }

  /** The host, with a new worker if there is none. */
  #connect(): Emulator {
    if (this.#host) {
      return this.#host;
    }
    if (!this.#canvas) {
      throw new Error("the screen is not ready");
    }
    const endpoint = this.#endpoint ?? this.#audio.takeEndpoint();
    if (!endpoint) {
      throw new Error(
        "the audio cannot be connected again. Reload the page to play.",
      );
    }
    this.#endpoint = endpoint.kind === "port" ? null : endpoint;
    const host = Emulator.connect(this.#canvas, endpoint, {
      onError: (message) => {
        // The worker is already terminated. Forget it and its canvas, so the next
        // start makes new ones.
        this.#retire();
        this.#host = null;
        this.#set({ canvasKey: this.#state.canvasKey + 1 });
        this.#leave(message);
      },
      onAudio: (samples) => this.#audio.feed(samples),
      onRumble: (on) => this.#rumble.set(on),
      onStats: publishStats,
    });
    this.#host = host;
    applyPictureSettings(host, this.#state.picture);
    this.#applyClock();
    host.setOutputRate(this.#audio.sampleRate);
    this.#set({ audioRing: endpoint.kind === "sab" });
    return host;
  }

  #run(host: Emulator): void {
    host.start();
    this.#stopTimers();
    this.#timers = [
      window.setInterval(() => void this.#save(), AUTOSAVE_MS),
      // The drift is measured over a minute or more, so it is sampled the whole
      // time, not only while the debug view shows it.
      window.setInterval(() => this.#audio.sampleTiming(), TIMING_MS),
    ];
    this.#set({ phase: "running" });
  }

  #stopTimers(): void {
    for (const id of this.#timers) {
      window.clearInterval(id);
    }
    this.#timers = [];
  }

  /**
   * Stop the game and its sound, and show the pause menu. The menu button and the
   * hidden page both use it, so a paused game never keeps its sound running.
   */
  readonly pause = (): void => {
    if (this.#state.phase !== "running" || !this.#game) {
      return;
    }
    this.#host?.pause();
    this.#rumble.set(false);
    void this.#audio.suspend();
    this.#stopTimers();
    this.#set({ phase: "paused", autoSavedAt: null });
    void this.#readAutoSaveTime(this.#game);
  };

  /** Read when the automatic save was made, for the pause menu's Load row. */
  async #readAutoSaveTime(game: Game): Promise<void> {
    try {
      // A save in progress lands first, so the row shows the latest one.
      await this.#saves;
      const stored = await loadProgress(game.key);
      if (this.#game === game && this.#state.phase === "paused") {
        this.#set({ autoSavedAt: stored?.slot0?.savedAt ?? null });
      }
    } catch (cause) {
      console.warn("auto save time not read:", cause);
    }
  }

  readonly resume = (): void => {
    if (!this.#host || !this.#game) {
      return;
    }
    // A tap, so the context may be restarted here.
    this.#audio.unlock();
    this.#run(this.#host);
  };

  /**
   * Restart the game as if the cartridge were power-cycled: the ROM boots again,
   * and the battery save is kept. The automatic save state is replaced with the
   * fresh boot at once, so the next launch starts from the title screen rather
   * than the state from before the reset.
   */
  readonly reset = async (): Promise<void> => {
    const host = this.#host;
    const game = this.#game;
    if (!host || !game) {
      return;
    }
    // A tap, so the context may be restarted here, before the awaits below.
    this.#audio.unlock();
    try {
      const { battery } = await host.snapshot();
      await host.load(game.rom, battery);
    } catch (cause) {
      this.#set({ error: `Could not restart the game: ${errorText(cause)}` });
      return;
    }
    // The game may have been left while it loaded.
    if (this.#game === game) {
      this.#run(host);
      void this.#save();
    }
  };

  /** Continue from the automatic save state, as it was at its last save. */
  readonly loadAutoSave = async (): Promise<void> => {
    const host = this.#host;
    const game = this.#game;
    if (!host || !game) {
      return;
    }
    // A tap, so the context may be restarted here, before the reads below.
    this.#audio.unlock();
    try {
      const stored = await loadProgress(game.key);
      // The game may have been left while the state was read.
      if (this.#game !== game) {
        return;
      }
      if (!stored?.slot0) {
        throw new Error("there is no save state yet");
      }
      await host.restore(new Uint8Array(stored.slot0.state));
    } catch (cause) {
      this.#set({
        error: `Could not load the save state: ${errorText(cause)}`,
      });
      return;
    }
    if (this.#game === game) {
      this.#run(host);
    }
  };

  /**
   * Leave the game for the library. The game is saved first, and the library
   * opens only then, so its rows show the save that was just made.
   */
  readonly quit = async (): Promise<void> => {
    if (!this.#game) {
      return;
    }
    // The save takes the game's key and asks the worker for the snapshot before
    // it returns, so retiring the game right after it is safe.
    const saved = this.#save();
    this.#retire();
    await saved;
    this.#leave(this.#state.error);
  };

  /** Show the library, with an error over it if there is one. */
  #leave(error: string | null): void {
    this.#set({ phase: "library", title: null, error });
  }

  /** Detach the running game from the input and stop it. The worker stays up. */
  #retire(): void {
    this.#stopTimers();
    this.#game?.detachInput();
    this.#game = null;
    this.#host?.pause();
    this.#host?.setMask(0);
    this.#rumble.set(false);
  }

  /**
   * Save the running game: its battery and its automatic save state, from one
   * snapshot. The key and the snapshot are asked for now, before any wait, so the
   * save is for the game that was running when it was asked for, even if that
   * game is retired straight after. The commits are queued, so each save lands
   * after the one before it and an older snapshot cannot overwrite a newer one.
   * A failed save is reported, and the saves after it still run.
   */
  #save(): Promise<void> {
    if (!this.#host || !this.#game) {
      return this.#saves;
    }
    const { key } = this.#game;
    const snapshot = this.#host.snapshot();
    // A failure is handled when this save's turn comes, not before, so it is not
    // reported as an unhandled rejection in the meantime.
    snapshot.catch(() => undefined);
    this.#saves = this.#saves.then(async () => {
      try {
        const { battery, state, frame, picture } = await snapshot;
        // The library picture is optional: without it the save still goes ahead.
        const thumb = await frameThumbnail(frame, picture).catch(
          (cause: unknown) => {
            console.warn("picture not made for the library:", cause);
            return null;
          },
        );
        await saveProgress(key, battery, { state, thumb });
      } catch (cause) {
        this.#set({
          error: `Could not save your progress: ${errorText(cause)}`,
        });
      }
    });
    return this.#saves;
  }

  // ---- settings and messages -------------------------------------------------

  /** Ask the audio to run. Call it synchronously inside a user gesture. */
  readonly unlockAudio = (): void => this.#audio.unlock();

  readonly toggleMute = (): void => {
    this.#audio.setMuted(!this.#audio.muted);
    this.#set({ muted: this.#audio.muted });
    this.#applyClock();
  };

  readonly cycleSpeed = (): void => {
    const index = SPEEDS.indexOf(this.#state.speed);
    this.#set({ speed: SPEEDS[(index + 1) % SPEEDS.length] ?? 1 });
    this.#applyClock();
  };

  #applyClock(): void {
    const { muted, speed } = this.#state;
    this.#host?.setClock(!muted, speedFactor(speed));
  }

  readonly cycleBlend = (): void =>
    this.#changePicture({
      blend: (this.#state.picture.blend + 1) % BLEND_MODES.length,
    });

  readonly toggleGrid = (): void =>
    this.#changePicture({ grid: !this.#state.picture.grid });

  readonly toggleColor = (): void =>
    this.#changePicture({ color: !this.#state.picture.color });

  #changePicture(change: Partial<PictureSettings>): void {
    const picture = { ...this.#state.picture, ...change };
    savePictureSettings(picture);
    if (this.#host) {
      applyPictureSettings(this.#host, picture);
    }
    this.#set({ picture });
  }

  readonly showError = (error: string): void => this.#set({ error });
  readonly dismissError = (): void => this.#set({ error: null });
  readonly dismissNotice = (): void => this.#set({ notice: null });
}
