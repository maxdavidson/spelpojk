/**
 * The audio lab: timed trials of the sound and speed settings, run on the phone
 * itself. Each trial reports what changed while it ran, so the reports from
 * different modes and devices can be compared side by side.
 */
import type { DebugStats } from "./debugStats";
import type { Sample } from "./timeseries";
import type { DeviceTiming } from "./audio";
import { histogramDelta } from "./histogram";
import {
  evenness,
  recentBuckets,
  recentValues,
  type Evenness,
  type SeriesKey,
} from "./timeseries";
import { speedFactor, speedLabel, type Speed } from "./pacingModes";

/** One configuration to run. */
export interface LabTrial {
  readonly name: string;
  readonly sound: boolean;
  readonly speed: Speed;
  /** The fill the audio timer holds the ring at, in frames. */
  readonly audioTarget: number;
  /** The audio timer's period, in milliseconds. */
  readonly timerMs: number;
  /** Who presents the frames; the page's display callbacks unless the trial says otherwise. */
  presenter?: "page" | "worker";
}

/**
 * The trials in the order they run: the committed audio settings first, with each
 * presenter, then auto as the reference. Earlier 512-frame and 8/16 ms timer trials
 * were dropped: 768 frames at 4 ms is the committed setting.
 */
export const LAB_TRIALS: readonly LabTrial[] = [
  {
    name: "sound · 1× · 768 frames · 4 ms",
    sound: true,
    speed: 1,
    audioTarget: 768,
    timerMs: 4,
  },
  {
    name: "sound · 1× · 2048 frames · 4 ms",
    sound: true,
    speed: 1,
    audioTarget: 2048,
    timerMs: 4,
  },
  {
    name: "sound · 1× · worker presents",
    sound: true,
    speed: 1,
    audioTarget: 768,
    timerMs: 4,
    presenter: "worker",
  },
  {
    name: "sound off · 1×",
    sound: false,
    speed: 1,
    audioTarget: 768,
    timerMs: 4,
  },
  {
    name: "sound off · 2×",
    sound: false,
    speed: 2,
    audioTarget: 768,
    timerMs: 4,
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
  setClock(sound: boolean, factor: number): void;
  setTuning(audioTarget: number, timerMs: number): void;
  setPresenter(choice: "page" | "worker"): void;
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
  readonly name: string;
  readonly sound: boolean;
  readonly speed: string;
  readonly audioTarget: number;
  readonly timerMs: number;
  readonly seconds: number;
  /** The settings the tester set for the trial. Stamped per trial, as results accumulate across runs. */
  readonly lowPowerMode: boolean;
  readonly unlockedRaf: boolean;
  readonly presenter: "page" | "worker";
  /** Who the worker reported presenting, at the end of the trial; "page" if it fell back. */
  readonly presenterActive: "page" | "worker";
  readonly sampleRate: number;
  readonly framesPerSecond: number;
  readonly underrunBlocks: number;
  readonly silentFrames: number;
  readonly overflowFrames: number;
  readonly stallEvents: number;
  readonly contextStateChanges: number;
  /** The last `seconds` of each series, as [seconds before the end, largest value] per 100 ms. */
  readonly series: Readonly<
    Record<SeriesKey, readonly (readonly [number, number])[]>
  >;
  /**
   * How evenly the trial's pictures were spaced: `presented` is the gap between
   * frames the worker or page drew; `onScreen` is how long each picture stayed up.
   */
  readonly evenness: {
    readonly presented: Evenness | null;
    readonly onScreen: Evenness | null;
  };
  readonly device: DeviceTiming | null;
  readonly hist: {
    readonly present: readonly number[];
    readonly raf: readonly number[];
    readonly timer: readonly number[];
    readonly audioTimer: readonly number[];
    readonly fill: readonly number[];
  };
}

/** The tester's settings for a run, recorded on each trial. */
export interface Conditions {
  readonly lowPowerMode: boolean;
  readonly unlockedRaf: boolean;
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
  conditions: Conditions,
): Promise<TrialResult | null> {
  api.setClock(trial.sound, speedFactor(trial.speed));
  api.setTuning(trial.audioTarget, trial.timerMs);
  api.setPresenter(trial.presenter ?? "page");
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
    sound: trial.sound,
    speed: speedLabel(trial.speed),
    audioTarget: trial.audioTarget,
    timerMs: trial.timerMs,
    presenter: trial.presenter ?? "page",
    presenterActive: a.presenter,
    seconds,
    lowPowerMode: conditions.lowPowerMode,
    unlockedRaf: conditions.unlockedRaf,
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
      shown: recentBuckets(api.history("shown"), seconds),
      step: recentBuckets(api.history("step"), seconds),
      speed: recentBuckets(api.history("speed"), seconds),
    },
    evenness: {
      presented: evenness(recentValues(api.history("present"), seconds)),
      onScreen: evenness(recentValues(api.history("shown"), seconds)),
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
