/**
 * The page's side of the emulator.
 *
 * The core runs in a worker (see `emulator.worker.ts`): the frame clock, the
 * presentation and the audio production all happen there. This class starts
 * that worker, hands it the canvas and the audio endpoint, and relays
 * requests. It keeps the frame count current from the worker's state messages,
 * and passes the rumble motor on as it reports it.
 *
 * Nothing here draws or paces. A busy page delays a UI update, never a frame
 * or a sample.
 */
import type { ButtonMask } from "./buttons";
import type { DebugStats } from "./debugStats";
import { PACING_SETTINGS, type PacingMode } from "./pacingModes";
import { MS_EDGES, addToBin, emptyBins } from "./histogram";
import type { Sample } from "./timeseries";

/** The timer's period when it drives the ticks, in milliseconds. */
const TIMER_TICK_MS = 4;
/** Frames slower than this (under 40 Hz) hand the ticks to the timer... */
const SLOW_FRAME_MS = 25;
/** ...which hands them back once the frames run at 50 Hz or better. */
const FAST_FRAME_MS = 20;
/** How many recent frames judge the frame gaps. */
const FRAME_SAMPLES = 30;
/** The frame rate is measured over this many milliseconds of frames. */
const FRAME_RATE_WINDOW_MS = 10_000;
import type { AudioEndpoint, HostMessage, WorkerMessage } from "./protocol";

export type EmulatorStatus = "idle" | "running" | "paused" | "error";

/** The game as the worker holds it at one instant. */
export interface Snapshot {
  /** Cartridge RAM, for the battery file. */
  battery: Uint8Array;
  /** The whole machine, to resume from (see `restore`). */
  state: Uint8Array;
  /** The last completed picture, as BGR555 words. */
  frame: Uint16Array;
}

/** What the page does with messages from the worker. */
export interface EmulatorHandlers {
  /** The emulator failed while running. */
  onError(message: string): void;
  /** Samples for the `page` audio route. The other routes never call it. */
  onAudio(samples: Float32Array): void;
  /** The debug view's stats, a few times a second while the game runs. */
  onStats(stats: DebugStats): void;
  /**
   * The cartridge's rumble motor, once per state message while the game runs.
   * Cartridges without a motor always report false.
   */
  onRumble(on: boolean): void;
}

interface Pending {
  resolve: (reply: WorkerMessage) => void;
  reject: (error: Error) => void;
}

export class Emulator {
  readonly #worker: Worker;
  readonly #handlers: EmulatorHandlers;
  /** False until the worker says it can receive messages. */
  #ready = false;
  /** Messages sent before the worker was ready, in order. */
  readonly #queued: {
    message: HostMessage;
    transfer: Transferable[];
  }[] = [];
  readonly #pending = new Map<number, Pending>();
  #nextId = 1;
  /** The page's animation-frame request that drives the ticks, or 0. */
  #frameRequest = 0;
  /** The timer that drives the ticks when the page's frames run slow, or 0. */
  #timer = 0;
  /** Whether the timer may take over the ticks while the page's frames run slow. */
  #timerFallback = true;
  /** Whether the page's frames are too slow to drive the ticks. */
  #slow = false;
  /** The pacing mode the page is set to. */
  readonly #frameGaps: number[] = [];
  #lastFrame = 0;
  /** Gaps between display callbacks and between timer callbacks, cumulative. */
  readonly #rafBins = emptyBins(MS_EDGES);
  readonly #timerBins = emptyBins(MS_EDGES);
  #lastTimer = 0;
  /** The shared count of pictures presented, and what the page has seen of it. */
  #shownCounter: Int32Array | null = null;
  #shownLast = -1;
  #shownRun = 0;
  readonly #shownPending: Sample[] = [];
  #presenterWorker = false;
  /** Points since the last report, for the time charts. */
  readonly #rafPending: Sample[] = [];
  readonly #timerPending: Sample[] = [];
  /** The core's frame count, with the time each count arrived, over the window. */
  #frameSamples: Array<[number, number]> = [];
  #statusValue: EmulatorStatus = "idle";

  /** Use `connect`, which also transfers the canvas and the audio endpoint. */
  constructor(worker: Worker, handlers: EmulatorHandlers) {
    this.#worker = worker;
    this.#handlers = handlers;
    this.#worker.onmessage = (event: MessageEvent<WorkerMessage>) => {
      this.#receive(event.data);
    };
    this.#worker.onerror = (event: ErrorEvent) => {
      this.#fail(event.message || "the emulator worker stopped");
    };
  }

  /**
   * Start the worker, and give it the canvas and the audio endpoint. A canvas
   * can be transferred only once, so connect at most once per canvas element.
   * Throws if the canvas cannot be transferred.
   */
  static connect(
    canvas: HTMLCanvasElement,
    audio: AudioEndpoint,
    handlers: EmulatorHandlers,
  ): Emulator {
    const offscreen = canvas.transferControlToOffscreen();
    const worker = new Worker(
      new URL("./emulator.worker.ts", import.meta.url),
      {
        type: "module",
      },
    );
    const emulator = new Emulator(worker, handlers);
    const transfer: Transferable[] = [offscreen];
    if (audio.kind === "port") {
      transfer.push(audio.port);
    }
    const shown =
      typeof SharedArrayBuffer === "undefined"
        ? null
        : new SharedArrayBuffer(4);
    emulator.#shownCounter = shown === null ? null : new Int32Array(shown);
    emulator.#send({ type: "init", canvas: offscreen, audio, shown }, transfer);
    return emulator;
  }

  /**
   * Load a ROM into the worker, replacing any game it is running. Resolves once
   * the core is ready. Rejects if the ROM is not bootable.
   */
  async load(rom: Uint8Array, battery: Uint8Array | null): Promise<void> {
    const romCopy = rom.slice();
    const batteryCopy = battery ? battery.slice() : null;
    const transfer: Transferable[] = [romCopy.buffer];
    if (batteryCopy) {
      transfer.push(batteryCopy.buffer);
    }
    await this.#request(
      (id) => ({ type: "load", id, rom: romCopy, battery: batteryCopy }),
      transfer,
    );
  }

  /** The game as the worker holds it now: battery, save state and picture. */
  async snapshot(): Promise<Snapshot> {
    const reply = await this.#request((id) => ({ type: "snapshot", id }), []);
    if (reply.type !== "snapshot") {
      throw new Error("the emulator sent an unexpected reply");
    }
    return { battery: reply.battery, state: reply.state, frame: reply.frame };
  }

  /** Resume the loaded game from a save state. It stays paused until `start`. */
  async restore(state: Uint8Array): Promise<void> {
    const copy = state.slice();
    await this.#request(
      (id) => ({ type: "restore", id, state: copy }),
      [copy.buffer],
    );
  }

  start(): void {
    this.#statusValue = "running";
    this.#send({ type: "start" });
    this.#frameGaps.length = 0;
    this.#lastFrame = 0;
    this.#lastTimer = 0;
    this.#frameSamples = [];
    if (this.#frameRequest === 0) {
      this.#frameRequest = requestAnimationFrame(this.#onFrame);
    }
    if (this.#timer === 0) {
      this.#timer = setInterval(this.#onTimer, TIMER_TICK_MS);
    }
  }

  pause(): void {
    this.#stopTicks();
    if (this.#statusValue !== "error") {
      this.#statusValue = "paused";
    }
    this.#send({ type: "pause" });
  }

  /** Write the whole held-button mask to the core. */
  setMask(mask: ButtonMask): void {
    this.#send({ type: "mask", mask });
  }

  /** Mix each frame with the ones before it by these weights, newest first. */
  /** Whether the audio clock is trimmed to hold the ring's fill. */
  setRateControl(on: boolean): void {
    this.#send({ type: "rateControl", on });
  }

  /** Hold the picture one frame further behind its sound, to check the sync. */
  setVideoDelay(on: boolean): void {
    this.#send({ type: "videoDelay", on });
  }

  setBlend(weights: readonly number[]): void {
    this.#send({ type: "blend", weights: [...weights] });
  }

  /** Stop the worker's game and release it. */
  dispose(): void {
    this.#stopTicks();
    this.#send({ type: "dispose" });
    this.#worker.terminate();
    for (const request of this.#pending.values()) {
      request.reject(new Error("the emulator was stopped"));
    }
    this.#pending.clear();
    this.#statusValue = "idle";
  }

  get status(): EmulatorStatus {
    return this.#statusValue;
  }

  /**
   * The emulated frame rate over the last few seconds, from when the frame
   * counts arrived here. Zero until there is a second of frames to measure.
   */
  get framesPerSecond(): number {
    const first = this.#frameSamples[0];
    const last = this.#frameSamples.at(-1);
    if (!first || !last) {
      return 0;
    }
    const seconds = (last[0] - first[0]) / 1000;
    return seconds >= 1 ? (last[1] - first[1]) / seconds : 0;
  }

  /**
   * The page's animation frames drive the core, not the worker's own: the worker's
   * frames ran a little slow on iOS (57 to 58 Hz) while the page's held 60 or 120.
   * In Low Power Mode the page's frames drop to about 24 Hz, too slow to carry
   * the audio, so a timer takes over the ticks until the frames speed up again.
   */
  readonly #onFrame = (time: number): void => {
    this.#noteFrame(time);
    this.#noteShown();
    if (!this.#timerDriven()) {
      this.#tick(time);
    }
    this.#frameRequest = requestAnimationFrame(this.#onFrame);
  };

  readonly #onTimer = (): void => {
    const now = performance.now();
    if (this.#lastTimer > 0) {
      addToBin(this.#timerBins, MS_EDGES, now - this.#lastTimer);
      this.#timerPending.push({ t: now, v: now - this.#lastTimer });
    }
    this.#lastTimer = now;
    if (this.#timerDriven()) {
      this.#tick(performance.now());
    }
  };

  #tick(time: number): void {
    // `sent` is on the epoch clock, so the worker can tell how long the message took.
    this.#send({
      type: "tick",
      time,
      sent: performance.timeOrigin + performance.now(),
      driver: this.#timerDriven() ? "timer" : "frame",
    });
  }

  /**
   * Keep the frame counts that fall within the frame-rate window. A count that
   * went backwards is a new game or a restored state, so the window starts over.
   */
  #noteFrames(frames: number): void {
    const now = performance.now();
    const last = this.#frameSamples.at(-1);
    if (last && frames < last[1]) {
      this.#frameSamples = [];
    }
    this.#frameSamples.push([now, frames]);
    // One sample older than the window is kept, so the window is measured whole.
    while (
      this.#frameSamples.length > 2 &&
      now - (this.#frameSamples[1]?.[0] ?? now) >= FRAME_RATE_WINDOW_MS
    ) {
      this.#frameSamples.shift();
    }
  }

  /** Whether the timer sends the ticks: while the page's frames run slow, if it may. */
  #timerDriven(): boolean {
    return this.#timerFallback && this.#slow;
  }

  /** Let the timer take over the ticks when the page's frames run slow, or not. */
  setTimerFallback(on: boolean): void {
    this.#timerFallback = on;
  }

  /** The rate the audio device runs at: the core makes its samples at this rate. */
  setOutputRate(hz: number): void {
    this.#send({ type: "outputRate", hz });
  }

  /** Tune the audio-paced mode: the ring's fill target, and the audio timer's period. */
  setTuning(audioTarget: number, timerMs: number): void {
    this.#send({ type: "tuning", audioTarget, timerMs });
  }

  /**
   * Who presents the picture: the page's ticks (the default), or the worker's own
   * animation frames.
   */
  setPresenter(choice: "page" | "worker"): void {
    this.#sendPresenter(choice === "worker");
  }

  #sendPresenter(fromWorker: boolean): void {
    if (fromWorker === this.#presenterWorker) {
      return;
    }
    this.#presenterWorker = fromWorker;
    this.#send({ type: "presenter", fromWorker });
  }

  /**
   * At each display refresh, see whether the picture changed. The time a picture
   * stayed on screen is counted in refreshes, so it reads as a multiple of the
   * refresh period, the way frame pacing tools show it. Under Low Power Mode the
   * page samples at its own, slower, rate.
   */
  #noteShown(): void {
    const counter = this.#shownCounter;
    if (counter === null) {
      return;
    }
    const shown = Atomics.load(counter, 0);
    this.#shownRun += 1;
    if (shown === this.#shownLast) {
      return;
    }
    if (this.#shownLast >= 0) {
      this.#shownPending.push({
        t: performance.now(),
        v: this.#shownRun * this.#refreshPeriod(),
      });
    }
    this.#shownLast = shown;
    this.#shownRun = 0;
  }

  #refreshPeriod(): number {
    if (this.#frameGaps.length === 0) {
      return 16.67;
    }
    const sorted = [...this.#frameGaps].sort((a, b) => a - b);
    return sorted[sorted.length >> 1] ?? 16.67;
  }

  /** Set the pacing mode: the lock and the audio pace, in the worker. */
  setPacing(mode: PacingMode): void {
    const { lock, audio } = PACING_SETTINGS[mode];
    this.#send({ type: "pacing", lock, audio });
  }

  /** Judge the frame rate from recent frames: slow ones hand the ticks to the timer. */
  #noteFrame(time: number): void {
    if (this.#lastFrame > 0) {
      addToBin(this.#rafBins, MS_EDGES, time - this.#lastFrame);
      this.#rafPending.push({ t: time, v: time - this.#lastFrame });
      this.#frameGaps.push(time - this.#lastFrame);
      if (this.#frameGaps.length > FRAME_SAMPLES) {
        this.#frameGaps.shift();
      }
    }
    this.#lastFrame = time;
    if (this.#frameGaps.length < FRAME_SAMPLES) {
      return;
    }
    const sorted = [...this.#frameGaps].sort((a, b) => a - b);
    const median = sorted[sorted.length >> 1] ?? 0;
    if (median > SLOW_FRAME_MS) {
      this.#slow = true;
    } else if (median < FAST_FRAME_MS) {
      this.#slow = false;
    }
  }

  #stopTicks(): void {
    if (this.#frameRequest !== 0) {
      cancelAnimationFrame(this.#frameRequest);
    }
    this.#frameRequest = 0;
    if (this.#timer !== 0) {
      clearInterval(this.#timer);
    }
    this.#timer = 0;
  }

  #send(message: HostMessage, transfer: Transferable[] = []): void {
    if (!this.#ready) {
      this.#queued.push({ message, transfer });
      return;
    }
    this.#worker.postMessage(message, transfer);
  }

  #request(
    build: (id: number) => HostMessage,
    transfer: Transferable[],
  ): Promise<WorkerMessage> {
    const id = this.#nextId;
    this.#nextId += 1;
    return new Promise((resolve, reject) => {
      this.#pending.set(id, { resolve, reject });
      this.#send(build(id), transfer);
    });
  }

  #receive(message: WorkerMessage): void {
    switch (message.type) {
      case "ready":
        this.#ready = true;
        for (const { message: queued, transfer } of this.#queued) {
          this.#worker.postMessage(queued, transfer);
        }
        this.#queued.length = 0;
        return;
      case "state":
        this.#noteFrames(message.frames);
        // A state message can still be in flight when the game pauses. It must
        // not start the motor again, since nothing would stop it.
        if (this.#statusValue === "running") {
          this.#handlers.onRumble(message.rumble);
        }
        return;
      case "audio":
        this.#handlers.onAudio(message.samples);
        return;
      case "stats":
        this.#handlers.onStats({
          ...message.stats,
          hist: {
            ...message.stats.hist,
            raf: [...this.#rafBins],
            timer: [...this.#timerBins],
          },
          points: {
            ...message.stats.points,
            raf: this.#rafPending.splice(0),
            timer: this.#timerPending.splice(0),
            shown: this.#shownPending.splice(0),
          },
        });
        return;
      case "loaded":
      case "restored":
      case "snapshot":
        this.#settle(message.id, message, null);
        return;
      case "error":
        if (message.id === null) {
          this.#fail(message.message);
        } else {
          this.#settle(message.id, null, new Error(message.message));
        }
        return;
    }
  }

  #settle(id: number, reply: WorkerMessage | null, error: Error | null): void {
    const request = this.#pending.get(id);
    if (!request) {
      return;
    }
    this.#pending.delete(id);
    if (error) {
      request.reject(error);
    } else if (reply) {
      request.resolve(reply);
    }
  }

  #fail(message: string): void {
    this.#statusValue = "error";
    for (const request of this.#pending.values()) {
      request.reject(new Error(message));
    }
    this.#pending.clear();
    this.#handlers.onError(message);
  }
}
