/**
 * The emulator worker: owns the wasm core, the frame clock, the frame
 * presentation and the audio production. The page only relays input and UI
 * requests, so a busy main thread (React rendering, layout, a long task) cannot
 * stall the game or its sound.
 *
 * Pacing is the wall-clock time that has elapsed (see `pacing.ts`). The core runs
 * on a short timer, so its samples reach the ring as they are made, and frames
 * are presented once per tick. The page's animation frames send the ticks, since
 * a dedicated worker's own frames ran slow on iOS.
 */
import initWasm, { Engine } from "spelpojk-wasm";
import { AudioRing } from "../audio/ring";
import { RING_FRAMES, RING_PREBUFFER_FRAMES } from "../audio/constants";
import { RateControl } from "../audio/rateControl";
import type { ButtonMask } from "./buttons";
import { SCREEN_HEIGHT, SCREEN_WIDTH } from "./geometry";
import { FrameRenderer } from "./frameRenderer";
import { Pacer } from "./pacing";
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
/** The clock the resampler was last given, for the debug view. */
let clockHz = 0;
/** What drives the ticks: the page's frames, or its timer when they run slow. */
let tickDriver: "frame" | "timer" = "frame";
/** Gathers the tick samples for the debug view. */
const statsCollector = new StatsCollector();
/** How often the debug view's stats are sent, in milliseconds. */
const REPORT_MS = 250;
let lastTickTime = 0;
let nextReportAt = 0;
const pixels = new Uint16Array(SCREEN_WIDTH * SCREEN_HEIGHT);
/** Scratch for the core's samples: at most one ring's worth per call. */
const samplesI16 = new Int16Array(RING_FRAMES * 2);
const samplesF32 = new Float32Array(RING_FRAMES * 2);
let running = false;
/** The last frame count presented, so a frame is presented once. */
let presentedFrames = 0;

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
    convertInterleaved(written);
    ring.push(samplesF32, written);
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
  const owed = pacer.owed(time);
  const fill = ring?.available() ?? 0;
  let trim = 0;
  let advanced = 0;
  if (owed > 0) {
    // The resampler is told the clock the core runs at, so the audio keeps its
    // rate per second of the host's time. The ring trims that by a fraction of
    // a percent, enough to hold its fill whatever the audio device's clock does.
    trim = ring && rateControlOn ? rateControl.update(fill) : 0;
    clockHz = pacer.cyclesPerSecond / (1 + trim);
    engine.setAudioClock(clockHz);
    advanced = engine.tickCycles(owed);
    pacer.ran(owed, advanced);
    pumpAudio();
  }
  const presented = frame();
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
        time,
        {
          refreshHz: pacer.refreshHz,
          ticksPerFrame: pacer.ticksPerFrame,
          cyclesPerSecond: pacer.cyclesPerSecond,
          driver: tickDriver,
        },
        ring?.diagnostics() ?? {
          underrunBlocks: 0,
          silentFrames: 0,
          overflowFrames: 0,
        },
      ),
    });
  }
}

/** Present a frame once, when it completes, at the display's rate. */
/** Returns whether a new frame was presented. */
function frame(): boolean {
  if (!engine) {
    return false;
  }
  const frames = engine.framesCompleted();
  if (frames !== presentedFrames) {
    presentedFrames = frames;
    present();
    postState();
    return true;
  }
  return false;
}

function start(): void {
  if (running) {
    return;
  }
  running = true;
  lastTickTime = 0;
  nextReportAt = 0;
  pacer.reset();
  rateControl = new RateControl(RING_PREBUFFER_FRAMES);
}

function pause(): void {
  running = false;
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
  presentedFrames = next.framesCompleted();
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
  presentedFrames = engine.framesCompleted();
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

function init(canvas: OffscreenCanvas, audio: AudioEndpoint): void {
  renderer = new FrameRenderer(canvas);
  renderer.setBlend(blendWeights);
  if (audio.kind === "sab") {
    ring = new AudioRing(audio.ring);
  } else if (audio.kind === "port") {
    port = audio.port;
  } else {
    pageAudio = true;
  }
}

// The wasm core is instantiated here, before any message is handled.
await initWasm();

scope.onmessage = (event: MessageEvent<HostMessage>) => {
  const message = event.data;
  switch (message.type) {
    case "init":
      try {
        init(message.canvas, message.audio);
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
