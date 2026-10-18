/**
 * The emulator worker: owns the wasm core, the frame clock, the frame
 * presentation and the audio production. The page only relays input and UI
 * requests, so a busy main thread (React rendering, layout, a long task) cannot
 * stall the game or its sound.
 *
 * Pacing is the wall-clock time that has elapsed (see `pacing.ts`), or, in the
 * audio-paced mode, the audio ring's fill (see `pacingModes.ts`). The core runs
 * on a short timer, so its samples reach the ring as they are made, and frames
 * are presented once per tick. The page's animation frames send the ticks, since
 * a dedicated worker's own frames ran slow on iOS.
 */
import initWasm, { Engine } from "spelpojk-wasm";
import { AudioRing } from "../audio/ring";
import {
  AUDIO_FILL_TARGET_FRAMES,
  RING_FRAMES,
  RING_PREBUFFER_FRAMES,
  SAMPLE_RATE,
} from "../audio/constants";
import { RateControl } from "../audio/rateControl";
import type { ButtonMask } from "./buttons";
import { SCREEN_HEIGHT, SCREEN_WIDTH } from "./geometry";
import { FrameRenderer } from "./frameRenderer";
import { Pacer } from "./pacing";
import { FILL_EDGES, MS_EDGES, addToBin, emptyBins } from "./histogram";
import type { Sample } from "./timeseries";
import { StatsCollector } from "./debugStats";
import type { AudioEndpoint, HostMessage, WorkerMessage } from "./protocol";

/**
 * The worker's global scope, typed by hand: the DOM library types `self` as a
 * window, and this file does not pull in the webworker library, which would
 * clash with the DOM types elsewhere in the program.
 */
interface WorkerScope {
  postMessage(message: WorkerMessage, transfer?: Transferable[]): void;
  onmessage: ((event: MessageEvent<HostMessage>) => void) | null;
  /** Present from the worker's own frames, where the worker has them. */
  requestAnimationFrame?(callback: (time: number) => void): number;
}
const scope = self as unknown as WorkerScope;

const I16_TO_F32 = 1 / 32768;

let engine: Engine | null = null;
let renderer: FrameRenderer | null = null;
/** The frame blend's weights, kept for a renderer made later. */
let blendWeights: number[] = [1];
let ring: AudioRing | null = null;
let port: MessagePort | null = null;
/** No worklet on the page: samples are posted to it instead. */
let pageAudio = false;
const pacer = new Pacer();
/** Holds the audio ring near its prebuffer by trimming the resampler's clock. */
let rateControl = new RateControl(RING_PREBUFFER_FRAMES);
/** Whether the rate control trims the clock; off gives the untrimmed clock. */
let rateControlOn = true;
/** Whether the audio ring sets the pace, instead of the wall clock. */
let audioDriven = false;
/** The rate the audio device runs at: the core makes its samples at this rate. */
let outputRate = SAMPLE_RATE;
/** The ring's read counter and when it last moved, for the stop check. */
let ringRead = 0;
let ringReadAt = 0;
/** Whether the device has stopped reading the ring; see `audioStopped`. */
let audioStalled = false;
/** The clock the resampler was last given, for the debug view. */
let clockHz = 0;
/** The worker's timer that makes the audio in the audio-paced mode, if running. */
let audioTimer: ReturnType<typeof setInterval> | null = null;
/** What drives the ticks: the page's frames, or its timer when they run slow. */
let tickDriver: "frame" | "timer" = "frame";
/** Gathers the tick samples for the debug view. */
const statsCollector = new StatsCollector();
/** How often the debug view's stats are sent, in milliseconds. */
const REPORT_MS = 250;
/** How long a full ring may go unread before the audio counts as stopped. */
const AUDIO_STALL_MS = 100;
/** How often the audio timer tops the ring up, in milliseconds. */
const AUDIO_TIMER_MS = 4;
/** The fill the ring is held at, and the audio timer's period: the lab tunes both. */
let audioTargetFrames = AUDIO_FILL_TARGET_FRAMES;
let audioTimerMs = AUDIO_TIMER_MS;
/** How many times the device has stopped reading the ring. */
let stallEvents = 0;
/** When the audio timer last ran, and when a frame was last presented, for the gaps. */
let lastProduceAt = 0;
let lastPresentAt = 0;
/** Counts of each timing, cumulative since the worker started. */
const presentBins = emptyBins(MS_EDGES);
const audioTimerBins = emptyBins(MS_EDGES);
const fillBins = emptyBins(FILL_EDGES);
/** Points made since the last report, for the time charts. */
const presentPending: Sample[] = [];
const audioTimerPending: Sample[] = [];
const fillPending: Sample[] = [];
/** Cuts a pending list short, so a page that stops reading cannot grow it. */
function pushPending(list: Sample[], t: number, v: number): void {
  list.push({ t, v });
  if (list.length > 4000) {
    list.shift();
  }
}
let lastTickTime = 0;
let nextReportAt = 0;
const pixels = new Uint16Array(SCREEN_WIDTH * SCREEN_HEIGHT);
/** Scratch for the core's samples: at most one ring's worth per call. */
const samplesI16 = new Int16Array(RING_FRAMES * 2);
const samplesF32 = new Float32Array(RING_FRAMES * 2);
let running = false;
/** The last frame count captured, so each frame is captured once. */
let capturedFrames = 0;
/** Completed frames waiting to be shown, oldest first. */
const frameQueue: Uint16Array[] = [];
/** Whether the reserve has been built up, so frames may be shown. */
let primed = false;
/** Whether the picture runs one frame further behind than its reserve, to check it against the sound. */
let videoDelay = false;
const FRAME_QUEUE_MAX = 4;
/** Page ticks since the page last presented a frame. */
let ticksSincePresent = 0;

function post(message: WorkerMessage, transfer: Transferable[] = []): void {
  scope.postMessage(message, transfer);
}

function errorText(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause);
}

function postState(): void {
  if (!engine) {
    return;
  }
  post({
    type: "state",
    frames: engine.framesCompleted(),
    rumble: engine.rumble(),
  });
}

/** Draw the core's completed frame. */
function present(): void {
  if (!engine || !renderer) {
    return;
  }
  if (engine.copyCompletedFrameBgr555(pixels) === 0) {
    return;
  }
  renderer.draw(pixels);
}

/** Convert the core's interleaved i16 samples to f32 into `samplesF32`. */
function convertInterleaved(frames: number): void {
  for (let i = 0; i < frames * 2; i += 1) {
    samplesF32[i] = (samplesI16[i] ?? 0) * I16_TO_F32;
  }
}

/**
 * Whether the device has stopped reading the ring. A ring holding its prebuffer
 * that the worklet has not drained for a while means the context is suspended
 * or was interrupted. The game then keeps its own pace and drops its samples,
 * rather than freezing on a full ring or queueing stale sound behind it.
 */
function audioStopped(time: number, fill: number): boolean {
  const read = ring?.consumed() ?? 0;
  // Below the fill target the worklet may still be waiting to start, which is not
  // a stop, so the clock is kept at the present.
  if (read !== ringRead || fill < audioTargetFrames) {
    ringRead = read;
    ringReadAt = time;
  }
  return time - ringReadAt >= AUDIO_STALL_MS;
}

/** Move what the core has mixed since the last call to the audio transport. */
function pumpAudio(): void {
  if (!engine || engine.audioFramesAvailable() === 0) {
    return;
  }
  const written = engine.copyAudioStereo(samplesI16);
  if (written === 0) {
    return;
  }
  engine.consumeAudio(written);
  if (ring) {
    // A stopped device takes no samples: they are dropped, not queued behind
    // the ones it would play once it runs again.
    if (!audioStalled) {
      convertInterleaved(written);
      ring.push(samplesF32, written);
    }
  } else if (port) {
    // A fresh packet each time: the port takes it by transfer, so nothing is
    // copied on the way to the worklet.
    const packet = new Float32Array(written * 2);
    for (let i = 0; i < written * 2; i += 1) {
      packet[i] = (samplesI16[i] ?? 0) * I16_TO_F32;
    }
    port.postMessage({ samples: packet }, [packet.buffer]);
  } else if (pageAudio) {
    convertInterleaved(written);
    const packet = samplesF32.slice(0, written * 2);
    post({ type: "audio", samples: packet }, [packet.buffer]);
  }
}

/**
 * Whether the audio timer makes the audio: the audio sets the pace, and the ring
 * has not stopped. The core then runs on the timer, and a tick only presents.
 */
function timerMakesAudio(): boolean {
  return audioDriven && ring !== null && !audioStalled;
}

/**
 * Top the ring up to its fill target, with the core run to match the device's
 * clock. The timer runs on the worker, so a stall on the page cannot starve the
 * device. The clock is untrimmed, so the device's clock sets the rate.
 */
function produceAudio(): void {
  if (!engine || !ring || !audioDriven || !running) {
    return;
  }
  const now = performance.now();
  if (lastProduceAt > 0) {
    addToBin(audioTimerBins, MS_EDGES, now - lastProduceAt);
    pushPending(audioTimerPending, now, now - lastProduceAt);
  }
  lastProduceAt = now;
  const fill = ring.available();
  addToBin(fillBins, FILL_EDGES, fill);
  pushPending(fillPending, now, fill);
  setStalled(audioStopped(now, fill));
  if (audioStalled) {
    return;
  }
  engine.setOutputRate(outputRate);
  clockHz = pacer.cyclesPerSecond;
  engine.setAudioClock(clockHz);
  const missing = Math.max(0, audioTargetFrames - fill);
  const owed = Math.round((missing * clockHz) / outputRate);
  if (owed > 0) {
    engine.tickCycles(owed);
    pumpAudio();
    captureFrame();
  }
}

/** Set whether the device has stopped, counting each time it stops. */
function setStalled(next: boolean): void {
  if (next && !audioStalled) {
    stallEvents += 1;
  }
  audioStalled = next;
}

/** Set the audio-paced fill target and timer period, and restart the timer with them. */
function setTuning(target: number, timerMs: number): void {
  audioTargetFrames = target;
  audioTimerMs = timerMs;
  if (audioTimer !== null) {
    clearInterval(audioTimer);
    audioTimer = null;
  }
  syncAudioTimer();
}

/** Run the audio timer while it makes the audio, and stop it otherwise. */
function syncAudioTimer(): void {
  const wanted = running && audioDriven && ring !== null;
  if (wanted && audioTimer === null) {
    audioTimer = setInterval(produceAudio, audioTimerMs);
    lastProduceAt = 0;
  } else if (!wanted && audioTimer !== null) {
    clearInterval(audioTimer);
    audioTimer = null;
  }
}

/**
 * One display tick, at the time the display shows it: run the core up to that
 * time, pump its samples out, and present the frame it has completed. The frame
 * is then exactly the one due at that tick, not one finished somewhere between
 * two ticks, so the picture keeps the display's rhythm.
 */
function tick(time: number, delivery: number): void {
  if (!engine) {
    return;
  }
  const interval = lastTickTime === 0 ? 0 : time - lastTickTime;
  lastTickTime = time;
  const wallOwed = pacer.owed(time);
  const fill = ring?.available() ?? 0;
  if (ring) {
    addToBin(fillBins, FILL_EDGES, fill);
    pushPending(fillPending, performance.now(), fill);
  }
  const wasStalled = audioStalled;
  // While the audio timer makes the audio, it does the stop check, on the same
  // clock as here: the worker's own.
  if (!timerMakesAudio()) {
    setStalled(ring !== null && audioStopped(performance.now(), fill));
  }
  // The first tick after a stop still reads the stale ring, which the worklet has
  // only just cut back. The rate control leaves that tick out of its average.
  const resumed = wasStalled && !audioStalled;
  engine.setOutputRate(outputRate);
  let owed = 0;
  let trim = 0;
  let advanced = 0;
  if (!timerMakesAudio() && wallOwed > 0) {
    owed = wallOwed;
    // The resampler is told the clock the core runs at, so the audio keeps its
    // rate per second of the host's time. The ring trims that by a fraction of
    // a percent, enough to hold its fill whatever the audio device's clock does.
    trim =
      ring && rateControlOn && !audioStalled && !resumed
        ? rateControl.update(fill)
        : 0;
    clockHz = pacer.cyclesPerSecond / (1 + trim);
    engine.setAudioClock(clockHz);
    advanced = engine.tickCycles(wallOwed);
    pacer.ran(wallOwed, advanced);
    pumpAudio();
  }
  captureFrame();
  // The page presents on its own ticks. In audio-paced mode that is once per display
  // frame (the lock's ticks per frame), so the picture runs at the game's rate.
  ticksSincePresent += 1;
  const every = timerMakesAudio() ? Math.max(1, pacer.ticksPerFrame) : 1;
  let presented = false;
  if (!presentFromWorker && ticksSincePresent >= every) {
    ticksSincePresent = 0;
    presented = presentFrame();
  }
  statsCollector.record({
    interval,
    delivery,
    fill,
    trim,
    presented,
    owed,
    advanced,
    clockHz,
    rateControlOn,
  });
  if (time >= nextReportAt) {
    nextReportAt = time + REPORT_MS;
    post({
      type: "stats",
      stats: statsCollector.report(
        {
          refreshHz: pacer.refreshHz,
          ticksPerFrame: pacer.ticksPerFrame,
          cyclesPerSecond: pacer.cyclesPerSecond,
          driver: tickDriver,
          presenter: presentFromWorker ? "worker" : "page",
        },
        {
          ...(ring?.diagnostics() ?? {
            underrunBlocks: 0,
            silentFrames: 0,
            overflowFrames: 0,
          }),
          sampleRate: outputRate,
          stalled: audioStalled,
          target: timerMakesAudio() ? audioTargetFrames : RING_PREBUFFER_FRAMES,
          stallEvents,
        },
        {
          present: [...presentBins],
          audioTimer: [...audioTimerBins],
          fill: [...fillBins],
        },
        {
          present: presentPending.splice(0),
          audioTimer: audioTimerPending.splice(0),
          fill: fillPending.splice(0),
        },
      ),
    });
  }
}

/**
 * Copy each frame the core completes into the queue, in order. The core keeps only
 * its latest frame, so a frame completed between two presentations would be lost.
 */
function captureFrame(): void {
  if (!engine) {
    return;
  }
  const frames = engine.framesCompleted();
  if (frames === capturedFrames) {
    return;
  }
  capturedFrames = frames;
  if (engine.copyCompletedFrameBgr555(pixels) === 0) {
    return;
  }
  frameQueue.push(pixels.slice());
  if (frameQueue.length > FRAME_QUEUE_MAX) {
    frameQueue.shift();
  }
  postState();
}

/** Frames kept in hand before the oldest is shown: the reserve, plus one with video delay on. */
function reserveFrames(): number {
  return (timerMakesAudio() ? 2 : 1) + (videoDelay ? 1 : 0);
}

/**
 * Show the oldest queued frame, if there is one. Audio-paced mode holds one frame
 * in reserve, so a late frame leaves the picture on the last one rather than
 * stalling it. The reserve is built before the first frame is shown.
 */
function presentFrame(): boolean {
  if (!renderer) {
    return false;
  }
  // Never fall further behind than the reserve: older frames are skipped.
  const keep = reserveFrames();
  while (frameQueue.length > keep) {
    frameQueue.shift();
  }
  if (!primed) {
    if (frameQueue.length < keep) {
      return false;
    }
    primed = true;
  }
  const next = frameQueue.shift();
  if (next === undefined) {
    return false;
  }
  const now = performance.now();
  if (lastPresentAt > 0) {
    addToBin(presentBins, MS_EDGES, now - lastPresentAt);
    pushPending(presentPending, now, now - lastPresentAt);
  }
  lastPresentAt = now;
  renderer.draw(next);
  if (shownCounter !== null) {
    Atomics.add(shownCounter, 0, 1);
  }
  return true;
}

/**
 * Whether the worker presents the frames, from its own animation frames, instead
 * of the page's ticks. Only where the worker has animation frames.
 */
let presentFromWorker = false;
let presentLoopOn = false;
/** Counts each picture presented, in shared memory, so the page can see it change. */
let shownCounter: Int32Array | null = null;

/** Present a frame on each of the worker's animation frames while the game runs. */
function presentLoop(): void {
  if (
    !presentFromWorker ||
    !running ||
    scope.requestAnimationFrame === undefined
  ) {
    presentLoopOn = false;
    return;
  }
  presentFrame();
  scope.requestAnimationFrame(presentLoop);
}

/** Start the worker's presenting loop, if it should run and is not already running. */
function syncPresentLoop(): void {
  if (
    presentFromWorker &&
    running &&
    !presentLoopOn &&
    scope.requestAnimationFrame !== undefined
  ) {
    presentLoopOn = true;
    scope.requestAnimationFrame(presentLoop);
  }
}

/** Choose who presents: the worker, if it has animation frames, or the page. */
function setPresenter(fromWorker: boolean): void {
  presentFromWorker = fromWorker && scope.requestAnimationFrame !== undefined;
  syncPresentLoop();
}

function start(): void {
  if (running) {
    return;
  }
  running = true;
  lastTickTime = 0;
  nextReportAt = 0;
  lastPresentAt = 0;
  pacer.reset();
  rateControl = new RateControl(RING_PREBUFFER_FRAMES);
  syncAudioTimer();
  syncPresentLoop();
}

function pause(): void {
  running = false;
  syncAudioTimer();
}

function setMask(mask: ButtonMask): void {
  if (!engine) {
    return;
  }
  engine.setButtonMask(mask);
}

/**
 * Replace the running game with a new one. Throws if the core cannot boot the
 * ROM, and then the old game is left in place (paused).
 */
function load(id: number, rom: Uint8Array, battery: Uint8Array | null): void {
  pause();
  const next = new Engine(rom);
  if (battery) {
    next.loadBattery(battery);
  }
  engine?.free();
  engine = next;
  capturedFrames = next.framesCompleted();
  frameQueue.length = 0;
  primed = false;
  renderer?.reset();
  pacer.reset();
  postState();
  post({ type: "loaded", id });
}

/**
 * Resume the game from a save state, paused: the restored picture is shown
 * until the page starts the game. Throws if the state cannot be loaded.
 */
function restore(id: number, state: Uint8Array): void {
  if (!engine) {
    throw new Error("no game is loaded");
  }
  engine.loadState(state);
  capturedFrames = engine.framesCompleted();
  frameQueue.length = 0;
  primed = false;
  renderer?.reset();
  present();
  postState();
  post({ type: "restored", id });
}

/**
 * The battery RAM, the save state and the picture, taken at one instant so the
 * three belong together.
 */
function snapshot(id: number): void {
  if (!engine) {
    throw new Error("no game is loaded");
  }
  engine.copyCompletedFrameBgr555(pixels);
  const battery = engine.saveBattery();
  const state = engine.saveState();
  const frame = pixels.slice();
  post({ type: "snapshot", id, battery, state, frame }, [
    battery.buffer,
    state.buffer,
    frame.buffer,
  ]);
}

function init(
  canvas: OffscreenCanvas,
  audio: AudioEndpoint,
  shown: SharedArrayBuffer | null,
): void {
  shownCounter = shown === null ? null : new Int32Array(shown);
  renderer = new FrameRenderer(canvas);
  renderer.setBlend(blendWeights);
  if (audio.kind === "sab") {
    ring = new AudioRing(audio.ring);
  } else if (audio.kind === "port") {
    port = audio.port;
  } else {
    pageAudio = true;
  }
  syncAudioTimer();
}

// The wasm core is instantiated here, before any message is handled.
await initWasm();

scope.onmessage = (event: MessageEvent<HostMessage>) => {
  const message = event.data;
  switch (message.type) {
    case "init":
      try {
        init(message.canvas, message.audio, message.shown);
      } catch (cause) {
        post({ type: "error", id: null, message: errorText(cause) });
      }
      break;
    case "load":
      try {
        load(message.id, message.rom, message.battery);
      } catch (cause) {
        post({ type: "error", id: message.id, message: errorText(cause) });
      }
      break;
    case "start":
      start();
      break;
    case "tick":
      if (running) {
        // How long the tick's message took to arrive, on the epoch clock both sides share.
        const delivery =
          performance.timeOrigin + performance.now() - message.sent;
        tickDriver = message.driver;
        tick(message.time, delivery);
      }
      break;
    case "pause":
      pause();
      postState();
      break;
    case "mask":
      setMask(message.mask);
      break;
    case "tuning":
      setTuning(message.audioTarget, message.timerMs);
      break;
    case "outputRate":
      outputRate = message.hz;
      break;
    case "presenter":
      setPresenter(message.fromWorker);
      break;
    case "pacing":
      pacer.setLock(message.lock);
      audioDriven = message.audio;
      syncAudioTimer();
      break;
    case "videoDelay":
      videoDelay = message.on;
      break;
    case "rateControl":
      // Turning it on starts from a clean average, not from an old one.
      if (message.on && !rateControlOn) {
        rateControl = new RateControl(RING_PREBUFFER_FRAMES);
      }
      rateControlOn = message.on;
      break;
    case "blend":
      blendWeights = message.weights;
      renderer?.setBlend(blendWeights);
      break;
    case "snapshot":
      try {
        snapshot(message.id);
      } catch (cause) {
        post({ type: "error", id: message.id, message: errorText(cause) });
      }
      break;
    case "restore":
      try {
        restore(message.id, message.state);
      } catch (cause) {
        post({ type: "error", id: message.id, message: errorText(cause) });
      }
      break;
    case "dispose":
      pause();
      renderer?.dispose();
      renderer = null;
      engine?.free();
      engine = null;
      break;
  }
};

// Only now can the page's messages arrive: see the `ready` message.

post({ type: "ready" });
