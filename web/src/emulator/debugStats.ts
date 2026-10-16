/**
 * What the debug view shows: the frame pacing, the audio clock and the ring,
 * gathered in the worker on each display tick and reported a few times a second.
 */

/** How many recent ticks the view's graphs show. */
export const SERIES_LENGTH = 120;

export interface DebugStats {
  /** What drives the ticks: the page's frames, or its timer when they run slow. */
  driver: "frame" | "timer";
  /** The measured display refresh rate, in Hz; 0 until it is measured. */
  refreshHz: number;
  /** Display ticks per game frame while locked to 60 Hz; 0 when not locked. */
  ticksPerFrame: number;
  /** The T-cycles per second the game is due to run at. */
  cyclesPerSecond: number;
  /** The clock the resampler was last given, in T-cycles per second. */
  clockHz: number;
  /** The rate control's trim on that clock, as a share (0.001 is 0.1%). */
  trim: number;
  rateControlOn: boolean;
  /** The audio ring's fill now, and its range over the report window. */
  fill: number;
  fillMin: number;
  fillMax: number;
  /** The median display tick interval, and the spread of the recent ticks. */
  tickMs: number;
  tickSpreadMs: number;
  /** New frames presented per second, and the longest run of ticks without one. */
  framesPerSecond: number;
  longestHoldTicks: number;
  /** The T-cycles the last tick was due, and what the core ran. */
  owed: number;
  advanced: number;
  /** Counters the audio ring keeps: worklet underruns, silent frames, dropped frames. */
  underrunBlocks: number;
  silentFrames: number;
  overflowFrames: number;
  /** How long the ticks' messages took to arrive, median and worst, over the recent ticks. */
  deliveryMs: number;
  deliveryMaxMs: number;
  /** The recent series, oldest first, for the graphs. */
  series: { fill: number[]; trim: number[]; tick: number[] };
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
  #presented = 0;
  #holdRun = 0;
  #longestHold = 0;
  #fillMin = Number.POSITIVE_INFINITY;
  #fillMax = Number.NEGATIVE_INFINITY;
  #windowStart = -1;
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
      this.#presented += 1;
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
    now: number,
    pacing: {
      refreshHz: number;
      ticksPerFrame: number;
      cyclesPerSecond: number;
      driver: "frame" | "timer";
    },
    audio: {
      underrunBlocks: number;
      silentFrames: number;
      overflowFrames: number;
    },
  ): DebugStats {
    const last = this.#last;
    const seconds =
      this.#windowStart < 0 ? 0 : (now - this.#windowStart) / 1000;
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
      framesPerSecond: seconds > 0 ? this.#presented / seconds : 0,
      longestHoldTicks: Math.max(this.#longestHold, this.#holdRun),
      deliveryMs: median(this.#delivery),
      deliveryMaxMs: this.#delivery.reduce(
        (worst, value) => Math.max(worst, value),
        0,
      ),
      owed: last?.owed ?? 0,
      advanced: last?.advanced ?? 0,
      ...audio,
      series: {
        fill: [...this.#fill],
        trim: [...this.#trim],
        tick: [...this.#ticks],
      },
    };
    this.#windowStart = now;
    this.#presented = 0;
    this.#longestHold = 0;
    this.#fillMin = Number.POSITIVE_INFINITY;
    this.#fillMax = Number.NEGATIVE_INFINITY;
    return stats;
  }
}
