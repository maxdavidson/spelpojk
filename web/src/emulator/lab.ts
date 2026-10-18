/**
 * The audio lab: timed trials of the pacing and audio settings, run on the phone
 * itself. Each trial reports what changed while it ran, so the reports from
 * different modes and devices can be compared side by side.
 */
import type { DebugStats } from "./debugStats";
import type { Sample } from "./timeseries";
import type { DeviceTiming } from "./audio";
import { histogramDelta } from "./histogram";
import { recentBuckets, type SeriesKey } from "./timeseries";
import type { PacingMode } from "./pacingModes";

/** One configuration to run. */
export interface LabTrial {
  name: string;
  pacing: PacingMode;
  /** The fill the audio timer holds the ring at, in frames. */
  audioTarget: number;
  /** The audio timer's period, in milliseconds. */
  timerMs: number;
  /** Who presents the frames; the page's display callbacks unless the trial says otherwise. */
  presenter?: "page" | "worker";
}

/** The trials in the order they run. Each one changes one thing from the one before. */
export const LAB_TRIALS: readonly LabTrial[] = [
  {
    name: "audio · 768 frames · 4 ms",
    pacing: "audio",
    audioTarget: 768,
    timerMs: 4,
  },
  {
    name: "audio · 512 frames · 4 ms",
    pacing: "audio",
    audioTarget: 512,
    timerMs: 4,
  },
  {
    name: "audio · 1024 frames · 4 ms",
    pacing: "audio",
    audioTarget: 1024,
    timerMs: 4,
  },
  {
    name: "audio · 2048 frames · 4 ms",
    pacing: "audio",
    audioTarget: 2048,
    timerMs: 4,
  },
  {
    name: "audio · 512 frames · 8 ms",
    pacing: "audio",
    audioTarget: 512,
    timerMs: 8,
  },
  {
    name: "audio · 512 frames · 16 ms",
    pacing: "audio",
    audioTarget: 512,
    timerMs: 16,
  },
  {
    name: "auto · page frames, wall clock",
    pacing: "auto",
    audioTarget: 512,
    timerMs: 4,
  },
  {
    name: "timer driver · wall clock",
    pacing: "timer",
    audioTarget: 512,
    timerMs: 4,
  },
  {
    name: "audio · 768 frames · 4 ms · worker presents",
    pacing: "audio",
    audioTarget: 768,
    timerMs: 4,
    presenter: "worker",
  },
  {
    name: "auto · worker presents",
    pacing: "auto",
    audioTarget: 768,
    timerMs: 4,
    presenter: "worker",
  },
];

/** The settings the lab restores when it finishes. */
export const LAB_DEFAULT_TARGET = 768;
export const LAB_DEFAULT_TIMER_MS = 4;

/** Time after a trial starts before it is measured, to let the audio settle. */
const WARMUP_MS = 3000;
const POLL_MS = 200;

/** What the lab reads from the running game. */
export interface LabApi {
  setPacing(mode: PacingMode): void;
  setTuning(audioTarget: number, timerMs: number): void;
  setPresenter(fromWorker: boolean): void;
  /** The latest stats, or null before a game is running. */
  stats(): DebugStats | null;
  /** The emulated frame rate over the last few seconds. */
  framesPerSecond(): number;
  /** How many times the audio context has changed state so far. */
  stateChanges(): number;
  device(): DeviceTiming | null;
  /** The recent points of one series, oldest first. */
  history(key: SeriesKey): readonly Sample[];
}

/** What one trial measured: counts over the trial, and histograms of its timing. */
export interface TrialResult {
  name: string;
  pacing: PacingMode;
  audioTarget: number;
  timerMs: number;
  seconds: number;
  presenter: "page" | "worker";
  /** Who the worker reported presenting, at the end of the trial; "page" if it fell back. */
  presenterActive: "page" | "worker";
  sampleRate: number;
  framesPerSecond: number;
  underrunBlocks: number;
  silentFrames: number;
  overflowFrames: number;
  stallEvents: number;
  contextStateChanges: number;
  /** The last `seconds` of each series, as [seconds before the end, largest value] per 100 ms. */
  series: Record<SeriesKey, Array<[number, number]>>;
  device: DeviceTiming | null;
  hist: {
    present: number[];
    raf: number[];
    timer: number[];
    audioTimer: number[];
    fill: number[];
  };
}

interface Capture {
  stats: DebugStats;
  stateChanges: number;
}

const sleep = (ms: number) => new Promise((done) => setTimeout(done, ms));

function capture(api: LabApi): Capture | null {
  const stats = api.stats();
  return stats === null ? null : { stats, stateChanges: api.stateChanges() };
}

/**
 * Run one trial: set the configuration, wait for it to settle, then measure
 * for `seconds`. Returns null if the lab was cancelled during it.
 */
export async function runTrial(
  trial: LabTrial,
  seconds: number,
  api: LabApi,
  cancelled: () => boolean,
): Promise<TrialResult | null> {
  api.setPacing(trial.pacing);
  api.setTuning(trial.audioTarget, trial.timerMs);
  api.setPresenter((trial.presenter ?? "page") === "worker");
  await sleep(WARMUP_MS);
  const before = capture(api);
  if (before === null) {
    throw new Error("Start a game before running the lab.");
  }
  const until = Date.now() + seconds * 1000;
  while (Date.now() < until) {
    if (cancelled()) {
      return null;
    }
    await sleep(POLL_MS);
  }
  const after = capture(api);
  if (after === null) {
    throw new Error("The game stopped during the trial.");
  }
  const a = after.stats;
  const b = before.stats;
  return {
    name: trial.name,
    pacing: trial.pacing,
    audioTarget: trial.audioTarget,
    timerMs: trial.timerMs,
    presenter: trial.presenter ?? "page",
    presenterActive: a.presenter,
    seconds,
    sampleRate: a.sampleRate,
    framesPerSecond: api.framesPerSecond(),
    underrunBlocks: Math.max(0, a.underrunBlocks - b.underrunBlocks),
    silentFrames: Math.max(0, a.silentFrames - b.silentFrames),
    overflowFrames: Math.max(0, a.overflowFrames - b.overflowFrames),
    stallEvents: Math.max(0, a.stallEvents - b.stallEvents),
    contextStateChanges: Math.max(0, after.stateChanges - before.stateChanges),
    series: {
      present: recentBuckets(api.history("present"), seconds),
      raf: recentBuckets(api.history("raf"), seconds),
      timer: recentBuckets(api.history("timer"), seconds),
      audioTimer: recentBuckets(api.history("audioTimer"), seconds),
      fill: recentBuckets(api.history("fill"), seconds),
    },
    device: api.device(),
    hist: {
      present: histogramDelta(a.hist.present, b.hist.present),
      raf: histogramDelta(a.hist.raf, b.hist.raf),
      timer: histogramDelta(a.hist.timer, b.hist.timer),
      audioTimer: histogramDelta(a.hist.audioTimer, b.hist.audioTimer),
      fill: histogramDelta(a.hist.fill, b.hist.fill),
    },
  };
}

/** The report as text, ready to copy and send back. */
export function buildReport(
  trials: readonly TrialResult[],
  meta: {
    route: string;
    lowPowerMode: boolean;
    unlockedRaf: boolean;
    seconds: number;
  },
): string {
  return JSON.stringify(
    {
      app: "spelpojk audio lab",
      when: new Date().toISOString(),
      userAgent: navigator.userAgent,
      secureContext: window.isSecureContext,
      crossOriginIsolated: window.crossOriginIsolated,
      ...meta,
      trials,
    },
    null,
    1,
  );
}
