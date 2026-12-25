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
import initWasm, { Engine, inspectRom } from "spelpojk-wasm";
import { AudioRing } from "../audio/ring";
import {
  AUDIO_FILL_TARGET_FRAMES,
  RING_FRAMES,
  RING_PREBUFFER_FRAMES,
  SAMPLE_RATE,
} from "../audio/constants";
import type { ButtonMask } from "./buttons";
import {
  FRAME_CYCLES,
  MASTER_CLOCK,
  SCREEN_HEIGHT,
  SCREEN_WIDTH,
} from "./geometry";
import { FrameRenderer } from "./frameRenderer";
import { LockedPicture } from "./lockedPicture";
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
/** The module's memory: the frame and the samples are read from it in place. */
let wasmMemory: WebAssembly.Memory | null = null;
/** Views on `wasmMemory`, remade when it grows, which detaches the old buffer. */
let memoryU16 = new Uint16Array(0);
let memoryI16 = new Int16Array(0);

/** Make the memory views current. Call after the last engine call before a read. */
function syncMemoryViews(): void {
  const buffer = wasmMemory?.buffer;
  if (buffer !== undefined && memoryU16.buffer !== buffer) {
    memoryU16 = new Uint16Array(buffer);
    memoryI16 = new Int16Array(buffer);
  }
}

/**
 * Copy the core's completed frame into `out`, straight from wasm memory: the
 * bindings' copy would allocate in wasm and copy both ways on every call.
 */
function readFrame(out: Uint16Array): void {
  if (!engine) {
    return;
  }
  const at = engine.completedFramePtr() >>> 1;
  syncMemoryViews();
  out.set(memoryU16.subarray(at, at + out.length));
}
let renderer: FrameRenderer | null = null;
/** The frame blend's weights, kept for a renderer made later. */
let blendWeights: number[] = [1];
/** The pixel grid's gap and light, kept for a renderer made later. */
let gridGap = 0;
let gridLevel = 1;
/** Whether the player wants color correction; on unless the pause sheet turns it off. */
let colorCorrection = true;
/** Whether the loaded game is for a Game Boy Color: SameBoy corrects only those. */
let colorGame = false;
/** Tell the renderer the colors: SameBoy's accurate ones if wanted and a color game. */
function syncColors(): void {
  renderer?.setColorCorrection(colorCorrection && colorGame);
}
let ring: AudioRing | null = null;
let port: MessagePort | null = null;
/** No worklet on the page: samples are posted to it instead. */
let pageAudio = false;
const pacer = new Pacer();
/** Whether the audio ring sets the pace, instead of the wall clock. */
let audioDriven = false;

/** Whether the audio plays: the page wants sound, and the speed is 1x. */
function audioOn(): boolean {
  return soundWanted && speedFactor === 1;
}

/** Set the clock from the page: whether sound is wanted, and the speed. */
function setClock(sound: boolean, speed: number): void {
  const changed = speed !== speedFactor;
  speedFactor = speed;
  soundWanted = sound;
  pacer.setSpeed(speed);
  pacer.setLock(speed === 1);
  audioDriven = audioOn();
  engine?.setAudioEnabled(audioOn());
  if (changed) {
    pendingCycles = 0;
    pacer.reset();
  }
  syncAudioTimer();
  syncMaxLoop();
}

/** The rate the audio device runs at: the core makes its samples at this rate. */
let outputRate = SAMPLE_RATE;
/** The ring's read counter and when it last moved, for the stop check. */
let ringRead = 0;
let ringReadAt = 0;
/** Whether the device has stopped reading the ring; see `audioStopped`. */
let audioStalled = false;
/** The clock the resampler was last given, for the debug view. */
let clockHz = 0;
/** The rate and clock the core was last given. -1 until one is, and again after a new game. */
let appliedOutputRate = -1;
let appliedClockHz = -1;
/** The worker's timer that makes the audio in the audio-paced mode, if running. */
let audioTimer: ReturnType<typeof setInterval> | null = null;
/** The game's speed as a multiple of hardware speed: Infinity for as fast as possible. */
let speedFactor = 1;
/** Whether the page wants sound. It plays only at 1x. */
let soundWanted = true;
/** Cycles owed at a fixed speed above 1x, still to be run in chunks. */
let pendingCycles = 0;
/** Milliseconds of emulation per chunk at max speed, between yields. */
const MAX_CHUNK_MS = 12;

/**
 * A macrotask queue that does not clamp. setTimeout(0) is clamped to about 4 ms
 * after a few nested levels, which idles the max loop for as long as it works. A
 * message to a port is not clamped. One task at a time: the slot holds it until the
 * message arrives, so no closure is made per call.
 */
const macrotaskChannel = new MessageChannel();
let macrotask: (() => void) | null = null;
macrotaskChannel.port1.onmessage = () => {
  const task = macrotask;
  macrotask = null;
  task?.();
};

/** Run `task` as a new macrotask, after the current one. Only one may be queued. */
function queueMacrotask(task: () => void): void {
  macrotask = task;
  macrotaskChannel.port2.postMessage(null);
}

/** Whether a max-speed chunk is queued to run. */
let maxQueued = false;
/** Milliseconds spent emulating at max speed since the last report, and when it began. */
let busyMs = 0;
let busyWindowStart = 0;

/** The share of the time since the last report that max speed spent emulating. */
function takeBusyFraction(now: number): number {
  // The first window has no start: it is not measured.
  const window = busyWindowStart > 0 ? now - busyWindowStart : 0;
  const fraction = window > 0 ? busyMs / window : 0;
  busyMs = 0;
  busyWindowStart = now;
  return fraction;
}

/** Record the actual speed since the last sample, from the frames completed. */
function sampleSpeed(now: number, frames: number): void {
  if (lastSpeedAt > 0 && frames >= lastSpeedFrames) {
    const seconds = (now - lastSpeedAt) / 1000;
    if (seconds > 0) {
      pushPending(
        speedPending,
        now,
        (frames - lastSpeedFrames) / seconds / HARDWARE_FPS,
      );
    }
  }
  lastSpeedAt = now;
  lastSpeedFrames = frames;
}

/** Keep the max-speed loop queued while the game runs at max. */
function syncMaxLoop(): void {
  const wanted =
    running &&
    speedFactor > 1 &&
    (speedFactor === Infinity || pendingCycles > 0);
  if (wanted && !maxQueued) {
    maxQueued = true;
    queueMacrotask(runMaxChunk);
  }
}

/**
 * Run the core in chunks, yielding between them so messages can arrive. At max it
 * runs on until stopped. At a fixed speed it runs the cycles the ticks have owed,
 * and stops when they are paid.
 */
function runMaxChunk(): void {
  maxQueued = false;
  if (!engine || !running || speedFactor <= 1) {
    return;
  }
  const max = speedFactor === Infinity;
  const start = performance.now();
  const end = start + MAX_CHUNK_MS;
  while (performance.now() < end && (max || pendingCycles > 0)) {
    if (max) {
      engine.tickCycles(FRAME_CYCLES);
    } else {
      pendingCycles -= engine.tickCycles(Math.min(pendingCycles, FRAME_CYCLES));
    }
  }
  busyMs += performance.now() - start;
  syncMaxLoop();
}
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
const samplesF32 = new Float32Array(RING_FRAMES * 2);
let running = false;
/** The last frame count captured, so each frame is captured once. */
let capturedFrames = 0;
/** A captured frame: its pixels and its frame number. */
interface QueuedFrame {
  pixels: Uint16Array;
  index: number;
}
/** Completed frames waiting to be shown, oldest first. */
const frameQueue: QueuedFrame[] = [];
/** The frame number last shown, so each picture's step can be counted. */
let lastShownIndex = -1;
/** Game frames each picture advanced since the last report, for the steps chart. */
const stepPending: Sample[] = [];
/** Actual speed samples since the last report, and the frame count they were taken at. */
const speedPending: Sample[] = [];
let lastSpeedAt = 0;
let lastSpeedFrames = 0;
/** The frame rate the hardware runs at, for the actual speed. */
const HARDWARE_FPS = MASTER_CLOCK / FRAME_CYCLES;
/** Whether the reserve has been built up, so frames may be shown. */
let primed = false;
const FRAME_QUEUE_MAX = 8;
/**
 * Frames not in the queue, to capture into. One more than the queue holds, so
 * a capture always finds one and no frame is allocated while the game runs.
 */
const freeFrames: QueuedFrame[] = Array.from(
  { length: FRAME_QUEUE_MAX + 1 },
  () => ({ pixels: new Uint16Array(SCREEN_WIDTH * SCREEN_HEIGHT), index: 0 }),
);

/** Drop the oldest queued frame, back to the free ones. */
function dropOldestFrame(): void {
  const frame = frameQueue.shift();
  if (frame !== undefined) {
    freeFrames.push(frame);
  }
}

/** Empty the queue, back to the free frames. */
function clearFrameQueue(): void {
  while (frameQueue.length > 0) {
    dropOldestFrame();
  }
}
/** Locked and audio-paced: which frame each tick shows. */
const lockedPicture = new LockedPicture();
/** Locked ticks so far: at 120 Hz, the even ones run a frame and the odd ones wait. */
let lockedTickCount = 0;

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
  readFrame(pixels);
  renderer.draw(pixels);
}

/**
 * Convert `frames` of the core's interleaved i16 samples, from `at` in the
 * memory view, to f32 in `out`.
 */
function convertInterleaved(
  at: number,
  frames: number,
  out: Float32Array,
): void {
  for (let i = 0; i < frames * 2; i += 1) {
    out[i] = (memoryI16[at + i] ?? 0) * I16_TO_F32;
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
  if (!engine) {
    return;
  }
  const written = Math.min(engine.audioFramesAvailable(), RING_FRAMES);
  if (written === 0) {
    return;
  }
  // The samples are read in place, before they are consumed.
  const at = engine.audioPtr() >>> 1;
  syncMemoryViews();
  if (ring) {
    // A stopped device takes no samples: they are dropped, not queued behind
    // the ones it would play once it runs again.
    if (!audioStalled) {
      convertInterleaved(at, written, samplesF32);
      ring.push(samplesF32, written);
    }
  } else if (port) {
    // A fresh packet each time: the port takes it by transfer, so nothing is
    // copied on the way to the worklet.
    const packet = new Float32Array(written * 2);
    convertInterleaved(at, written, packet);
    port.postMessage({ samples: packet }, [packet.buffer]);
  } else if (pageAudio) {
    convertInterleaved(at, written, samplesF32);
    const packet = samplesF32.slice(0, written * 2);
    post({ type: "audio", samples: packet }, [packet.buffer]);
  }
  engine.consumeAudio(written);
}

/** Give the core the output rate, unless it already has it. */
function applyOutputRate(): void {
  if (!engine || outputRate === appliedOutputRate) {
    return;
  }
  engine.setOutputRate(outputRate);
  appliedOutputRate = outputRate;
}

/** Give the core the clock in `clockHz`, unless it already has it. */
function applyAudioClock(): void {
  if (!engine || clockHz === appliedClockHz) {
    return;
  }
  engine.setAudioClock(clockHz);
  appliedClockHz = clockHz;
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
  applyOutputRate();
  clockHz = pacer.cyclesPerSecond;
  applyAudioClock();
  const missing = Math.max(0, audioTargetFrames - fill);
  const owed = Math.round((missing * clockHz) / outputRate);
  // Run to each frame boundary in turn and capture it: a late timer owes several
  // frames, and the core keeps only its latest.
  let left = owed;
  while (left > 0) {
    left -= engine.tickToVblank(left);
    captureFrame();
  }
  if (owed > 0) {
    pumpAudio();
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
  const wallOwed = speedFactor === Infinity ? 0 : pacer.owed(time);
  const fill = ring?.available() ?? 0;
  if (ring) {
    addToBin(fillBins, FILL_EDGES, fill);
    pushPending(fillPending, performance.now(), fill);
  }
  // While the audio timer makes the audio, it does the stop check, on the same
  // clock as here: the worker's own.
  if (!timerMakesAudio()) {
    setStalled(ring !== null && audioStopped(performance.now(), fill));
  }
  applyOutputRate();
  // Above 1x, and below max, the owed cycles run in chunks between messages, as max does.
  const chunked = speedFactor > 1 && speedFactor !== Infinity;
  if (chunked) {
    pendingCycles = Math.min(
      pendingCycles + wallOwed,
      speedFactor * MASTER_CLOCK,
    );
    syncMaxLoop();
  }
  // Locked and not making the audio: run to the frame boundaries the lock asks for.
  let handled = chunked;
  if (!timerMakesAudio() && pacer.lockedTick) {
    clockHz = pacer.cyclesPerSecond;
    applyAudioClock();
    const ran = runLockedFrames();
    if (ran !== null) {
      handled = true;
      pacer.ran(wallOwed, ran);
    }
  }
  if (!handled && !timerMakesAudio() && wallOwed > 0) {
    clockHz = pacer.cyclesPerSecond;
    applyAudioClock();
    const advanced = engine.tickCycles(wallOwed);
    pacer.ran(wallOwed, advanced);
    pumpAudio();
  }
  captureFrame();
  // The page presents on its own ticks. Locked and audio-paced, the picture moves by
  // the lock's step; otherwise it shows the oldest frame past the reserve.
  if (timerMakesAudio() && pacer.ticksPerFrame > 0) {
    if (!presentFromWorker) {
      presentLocked(interval);
    }
  } else {
    lockedPicture.reset();
    if (!presentFromWorker) {
      presentFrame();
    }
  }
  statsCollector.record({
    interval,
    delivery,
    fill,
    clockHz,
  });
  if (time >= nextReportAt) {
    nextReportAt = time + REPORT_MS;
    sampleSpeed(performance.now(), engine.framesCompleted());
    post({
      type: "stats",
      stats: statsCollector.report(
        {
          refreshHz: pacer.refreshHz,
          ticksPerFrame: pacer.ticksPerFrame,
          busy: takeBusyFraction(performance.now()),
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
          step: stepPending.splice(0),
          speed: speedPending.splice(0),
        },
      ),
    });
  }
}

/**
 * Run the game to whole frames, for a lock: one frame a tick at 60 Hz, two at 30 Hz,
 * and at 120 Hz a frame on every other tick. Each frame is copied out as it
 * completes, so no frame is lost. Returns the cycles run, or null when the lock is
 * one this does not handle.
 */
function runLockedFrames(): number | null {
  const ticksPerFrame = pacer.ticksPerFrame;
  let frames: number;
  if (ticksPerFrame === 0.5) {
    frames = 2;
  } else if (ticksPerFrame === 1) {
    frames = 1;
  } else if (ticksPerFrame === 2) {
    frames = lockedTickCount % 2 === 0 ? 1 : 0;
  } else {
    return null;
  }
  lockedTickCount += 1;
  if (!engine) {
    return null;
  }
  let advanced = 0;
  for (let n = 0; n < frames; n += 1) {
    advanced += engine.tickToVblank(2 * FRAME_CYCLES);
    captureFrame();
  }
  if (frames > 0) {
    pumpAudio();
  }
  return advanced;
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
  // The queue holds at most FRAME_QUEUE_MAX, so a free frame is always left.
  const frame = freeFrames.pop();
  if (frame === undefined) {
    return;
  }
  readFrame(frame.pixels);
  frame.index = frames;
  frameQueue.push(frame);
  if (frameQueue.length > FRAME_QUEUE_MAX) {
    dropOldestFrame();
  }
  postState();
}

/** Frames kept in hand before the oldest is shown: the reserve. */
function reserveFrames(): number {
  return timerMakesAudio() ? 2 : 1;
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
    dropOldestFrame();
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
  draw(next);
  return true;
}

/** Locked and audio-paced: show the frame the lock's step has reached (see `lockedPicture.ts`). */
function presentLocked(interval: number): boolean {
  if (!renderer) {
    return false;
  }
  const newest = frameQueue.at(-1)?.index;
  if (newest === undefined) {
    return false;
  }
  const due = lockedPicture.due(newest, interval, pacer.ticksPerFrame);
  // The newest queued frame at or before the one due.
  while ((frameQueue[1]?.index ?? Infinity) <= due) {
    dropOldestFrame();
  }
  const next = frameQueue[0];
  if (next === undefined || next.index > due || next.index === lastShownIndex) {
    return false;
  }
  frameQueue.shift();
  draw(next);
  return true;
}

/** Draw a frame taken off the queue, count its gap and its step, and free it. */
function draw(next: QueuedFrame): void {
  // The upload copies the pixels, so the frame is free again after it.
  freeFrames.push(next);
  if (!renderer) {
    return;
  }
  const now = performance.now();
  if (lastPresentAt > 0) {
    addToBin(presentBins, MS_EDGES, now - lastPresentAt);
    pushPending(presentPending, now, now - lastPresentAt);
  }
  lastPresentAt = now;
  // Game frames this picture advanced: 1 when every frame is shown, 2 when every
  // other one is.
  if (lastShownIndex >= 0) {
    pushPending(stepPending, now, next.index - lastShownIndex);
  }
  lastShownIndex = next.index;
  renderer.draw(next.pixels);
  if (shownCounter !== null) {
    Atomics.add(shownCounter, 0, 1);
  }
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
  // Cycles owed before a pause are not paid back as a burst on resume.
  pendingCycles = 0;
  running = true;
  syncMaxLoop();
  lastTickTime = 0;
  nextReportAt = 0;
  lastPresentAt = 0;
  pacer.reset();
  syncAudioTimer();
  syncPresentLoop();
}

function pause(): void {
  running = false;
  syncMaxLoop();
  syncAudioTimer();
}

/**
 * The buttons held now. Kept here, since a new core starts with none held and a
 * save state brings back the ones held when it was made.
 */
let heldMask: ButtonMask = 0;

function setMask(mask: ButtonMask): void {
  heldMask = mask;
  engine?.setButtonMask(mask);
}

/**
 * Replace the running game with a new one. Throws if the core cannot boot the
 * ROM, and then the old game is left in place (paused).
 */
function load(id: number, rom: Uint8Array, battery: Uint8Array | null): void {
  pause();
  const next = new Engine(rom);
  if (battery) {
    try {
      next.loadBattery(battery);
    } catch (cause) {
      next.free();
      throw cause;
    }
  }
  // SameBoy corrects only Game Boy Color palettes; the original's greys stay plain.
  const info = inspectRom(rom);
  colorGame = info.color !== "dmg";
  info.free();
  syncColors();
  engine?.free();
  engine = next;
  // A new core starts at the default rate and clock, so both are given again.
  appliedOutputRate = -1;
  appliedClockHz = -1;
  next.setAudioEnabled(audioOn());
  next.setButtonMask(heldMask);
  syncMaxLoop();
  capturedFrames = next.framesCompleted();
  clearFrameQueue();
  lastShownIndex = -1;
  primed = false;
  lockedPicture.reset();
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
  engine.setButtonMask(heldMask);
  capturedFrames = engine.framesCompleted();
  clearFrameQueue();
  lastShownIndex = -1;
  primed = false;
  lockedPicture.reset();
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
  readFrame(pixels);
  const battery = engine.saveBattery();
  const state = engine.saveState();
  const frame = pixels.slice();
  // The picture as the renderer drew it, in the colors on screen, for the thumbnail.
  const picture = renderer?.readPicture() ?? null;
  const transfer: ArrayBuffer[] = [battery.buffer, state.buffer, frame.buffer];
  if (picture) {
    transfer.push(picture.buffer);
  }
  post({ type: "snapshot", id, battery, state, frame, picture }, transfer);
}

function init(
  canvas: OffscreenCanvas,
  audio: AudioEndpoint,
  shown: SharedArrayBuffer | null,
): void {
  shownCounter = shown === null ? null : new Int32Array(shown);
  renderer = new FrameRenderer(canvas);
  renderer.setBlend(blendWeights);
  renderer.setGrid(gridGap, gridLevel);
  syncColors();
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
wasmMemory = (await initWasm()).memory;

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
    case "clock":
      setClock(message.sound, message.speed);
      break;
    case "blend":
      blendWeights = message.weights;
      renderer?.setBlend(blendWeights);
      break;
    case "color":
      colorCorrection = message.accurate;
      syncColors();
      break;
    case "grid":
      gridGap = message.gap;
      gridLevel = message.level;
      renderer?.setGrid(gridGap, gridLevel);
      break;
    case "screen":
      renderer?.resize(message.width, message.height);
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
