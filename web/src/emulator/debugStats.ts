/**
 * What the debug view shows: the frame pacing, the audio clock and the ring,
 * gathered in the worker on each display tick and reported a few times a second.
 */
import type { Sample } from "./timeseries";

/** How many recent ticks the view's graphs show. */
export const SERIES_LENGTH = 120;

export interface DebugStats {
  /** What drives the ticks: the page's frames, or its timer when they run slow. */
  readonly driver: "frame" | "timer";
  readonly presenter: "page" | "worker";
  /** The measured display refresh rate, in Hz; 0 until it is measured. */
  readonly refreshHz: number;
  /** Display ticks per game frame while locked to 60 Hz; 0 when not locked. */
  readonly ticksPerFrame: number;
  /** The T-cycles per second the game is due to run at. */
  readonly cyclesPerSecond: number;
  /** The clock the resampler was last given, in T-cycles per second. */
  readonly clockHz: number;
  /** The rate control's trim on that clock, as a share (0.001 is 0.1%). */
  readonly trim: number;
  readonly rateControlOn: boolean;
  /** The audio ring's fill now, and its range over the report window. */
  readonly fill: number;
  readonly fillMin: number;
  readonly fillMax: number;
  /** The median display tick interval, and the spread of the recent ticks. */
  readonly tickMs: number;
  readonly tickSpreadMs: number;
  /** The longest run of ticks without a new frame. */
  readonly longestHoldTicks: number;
  /** The T-cycles the last tick was due, and what the core ran. */
  readonly owed: number;
  readonly advanced: number;
  /** Counters the audio ring keeps: worklet underruns, silent frames, dropped frames. */
  readonly underrunBlocks: number;
  readonly silentFrames: number;
  readonly overflowFrames: number;
  /** The rate the core makes its samples at, and whether the device has stopped reading. */
  readonly sampleRate: number;
  readonly stalled: boolean;
  /** The fill the ring is held at, in frames. */
  readonly target: number;
  /** The points since the last report. The page adds `raf` and `timer`. */
  readonly points: {
    readonly present: readonly Sample[];
    readonly audioTimer: readonly Sample[];
    readonly fill: readonly Sample[];
    readonly raf: readonly Sample[];
    readonly timer: readonly Sample[];
    readonly shown: readonly Sample[];
  };
  /** How many times the device stopped reading the ring. */
  readonly stallEvents: number;
  /** Counts of each timing since the worker started. The page adds `raf` and `timer`. */
  readonly hist: {
    readonly present: readonly number[];
    readonly audioTimer: readonly number[];
    readonly fill: readonly number[];
    readonly raf: readonly number[];
    readonly timer: readonly number[];
  };
  /** How long the ticks' messages took to arrive, median and worst, over the recent ticks. */
  readonly deliveryMs: number;
  readonly deliveryMaxMs: number;
  /** The recent series, oldest first, for the graphs. */
  readonly series: {
    fill: readonly number[];
    trim: readonly number[];
    tick: readonly number[];
  };
}

export interface TickSample {
  /** Ms since the previous tick; 0 for the first. */
  interval: number;
  /** Ms the tick's message took to arrive from the page. */
  delivery: number;
  fill: number;
  trim: number;
  presented: boolean;
  owed: number;
  advanced: number;
  clockHz: number;
  rateControlOn: boolean;
}

function median(values: readonly number[]): number {
  const sorted = [...values].sort((a, b) => a - b);
  return sorted[sorted.length >> 1] ?? 0;
}

function push(series: number[], value: number): void {
  series.push(value);
  if (series.length > SERIES_LENGTH) {
    series.shift();
  }
}

/** Collects the tick samples, and summarises them for each report. */
export class StatsCollector {
  readonly #ticks: number[] = [];
  readonly #fill: number[] = [];
  readonly #trim: number[] = [];
  readonly #delivery: number[] = [];
  #holdRun = 0;
  #longestHold = 0;
  #fillMin = Number.POSITIVE_INFINITY;
  #fillMax = Number.NEGATIVE_INFINITY;
  #last: TickSample | null = null;

  record(sample: TickSample): void {
    if (sample.interval > 0) {
      push(this.#ticks, sample.interval);
    }
    push(this.#delivery, sample.delivery);
    push(this.#fill, sample.fill);
    push(this.#trim, sample.trim);
    this.#fillMin = Math.min(this.#fillMin, sample.fill);
    this.#fillMax = Math.max(this.#fillMax, sample.fill);
    if (sample.presented) {
      this.#longestHold = Math.max(this.#longestHold, this.#holdRun);
      this.#holdRun = 0;
    } else {
      this.#holdRun += 1;
    }
    this.#last = sample;
  }

  /**
   * The summary since the last call. `now` is the tick time that closes the
   * window; the audio counters and the pacing values come from the caller.
   */
  report(
    pacing: {
      refreshHz: number;
      ticksPerFrame: number;
      cyclesPerSecond: number;
      driver: "frame" | "timer";
      presenter: "page" | "worker";
    },
    audio: {
      underrunBlocks: number;
      silentFrames: number;
      overflowFrames: number;
      sampleRate: number;
      stalled: boolean;
      target: number;
      stallEvents: number;
    },
    histograms: { present: number[]; audioTimer: number[]; fill: number[] },
    points: { present: Sample[]; audioTimer: Sample[]; fill: Sample[] },
  ): DebugStats {
    const last = this.#last;
    const sorted = [...this.#ticks].sort((a, b) => a - b);
    const spread =
      sorted.length > 0 ? (sorted.at(-1) ?? 0) - (sorted[0] ?? 0) : 0;
    const stats: DebugStats = {
      ...pacing,
      clockHz: last?.clockHz ?? 0,
      trim: last?.trim ?? 0,
      rateControlOn: last?.rateControlOn ?? false,
      fill: last?.fill ?? 0,
      fillMin: Number.isFinite(this.#fillMin) ? this.#fillMin : 0,
      fillMax: Number.isFinite(this.#fillMax) ? this.#fillMax : 0,
      tickMs: median(this.#ticks),
      tickSpreadMs: spread,
      longestHoldTicks: Math.max(this.#longestHold, this.#holdRun),
      deliveryMs: median(this.#delivery),
      deliveryMaxMs: this.#delivery.reduce(
        (worst, value) => Math.max(worst, value),
        0,
      ),
      owed: last?.owed ?? 0,
      advanced: last?.advanced ?? 0,
      ...audio,
      hist: { ...histograms, raf: [], timer: [] },
      points: { ...points, raf: [], timer: [], shown: [] },
      series: {
        fill: [...this.#fill],
        trim: [...this.#trim],
        tick: [...this.#ticks],
      },
    };
    this.#longestHold = 0;
    this.#fillMin = Number.POSITIVE_INFINITY;
    this.#fillMax = Number.NEGATIVE_INFINITY;
    return stats;
  }
}
