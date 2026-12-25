/**
 * Timed values, for the debug view's charts and the lab's report. Each side keeps
 * its own clock: `t` is in milliseconds on the clock of the side that measured the
 * value, so a chart reads its own series against its own newest point.
 */

/** One measurement: when it was taken, and its value. */
export interface Sample {
  readonly t: number;
  readonly v: number;
}

/**
 * The series kept: the gaps between presented frames, audio timer runs and the
 * page's animation frames; the ring's fill; how long each picture stayed up; the
 * game frames each picture advanced; and the actual speed.
 */
export type SeriesKey =
  | "present"
  | "audioTimer"
  | "fill"
  | "raf"
  | "shown"
  | "step"
  | "speed";

export const SERIES_KEYS: readonly SeriesKey[] = [
  "present",
  "audioTimer",
  "fill",
  "raf",
  "shown",
  "step",
  "speed",
];

/** How much history is kept, in milliseconds. */
export const HISTORY_MS = 40_000;

/** The resolution of the kept history, in milliseconds: one bucket per point. */
export const HISTORY_BUCKET_MS = 100;

/**
 * The history with `points` added in time order, and what is older than the history
 * window dropped. Returns a new array: the one passed in is never changed.
 */
export function appendHistory(
  history: readonly Sample[],
  points: readonly Sample[],
  bucket: boolean,
): Sample[] {
  // A bucketed series keeps the largest value in each bucket. That is for the
  // audio timer, which at 4 ms would otherwise keep about 10,000 points in the
  // window. Every other series keeps each point, so the lab's evenness counts
  // are of gaps, not of buckets.
  const all = [...history];
  for (const point of points) {
    if (!bucket) {
      all.push(point);
      continue;
    }
    const t = Math.floor(point.t / HISTORY_BUCKET_MS) * HISTORY_BUCKET_MS;
    const last = all.at(-1);
    if (last && last.t === t) {
      all[all.length - 1] = { t, v: Math.max(last.v, point.v) };
    } else {
      all.push({ t, v: point.v });
    }
  }
  const newest = all.at(-1)?.t ?? 0;
  const first = all.findIndex((point) => newest - point.t <= HISTORY_MS);
  return first > 0 ? all.slice(first) : all;
}

/**
 * The last `seconds` of a series, as [seconds before its newest point, largest
 * value] for each bucket of `bucketMs`, oldest first. Keeps a report small
 * without losing the spikes.
 */
export function recentBuckets(
  points: readonly Sample[],
  seconds: number,
  bucketMs = 100,
): Array<[number, number]> {
  const newest = points.at(-1)?.t ?? 0;
  const buckets = new Map<number, number>();
  for (const point of points) {
    const age = newest - point.t;
    if (age > seconds * 1000) {
      continue;
    }
    const bucket = Math.floor(age / bucketMs);
    buckets.set(
      bucket,
      Math.max(buckets.get(bucket) ?? Number.NEGATIVE_INFINITY, point.v),
    );
  }
  return [...buckets.entries()]
    .sort((a, b) => b[0] - a[0])
    .map(([bucket, value]) => [
      Math.round(bucket * bucketMs) / 1000,
      Math.round(value * 100) / 100,
    ]);
}

/** The values of a series over the last `seconds`, oldest first, none combined. */
export function recentValues(
  points: readonly Sample[],
  seconds: number,
): number[] {
  const newest = points.at(-1)?.t ?? 0;
  return points
    .filter((point) => newest - point.t <= seconds * 1000)
    .map((point) => point.v);
}

/** How evenly a run of holds or gaps is spaced. */
export interface Evenness {
  readonly count: number;
  readonly medianMs: number;
  readonly p95Ms: number;
  readonly maxMs: number;
  /** The share of values more than a quarter away from the median. */
  readonly unevenShare: number;
}

/** The spread of the values, or null with fewer than two of them. */
export function evenness(values: readonly number[]): Evenness | null {
  if (values.length < 2) {
    return null;
  }
  const sorted = [...values].sort((a, b) => a - b);
  const at = (p: number) =>
    sorted[Math.min(sorted.length - 1, Math.floor(p * sorted.length))] ?? 0;
  const medianMs = at(0.5);
  const off = values.filter(
    (value) => Math.abs(value - medianMs) > 0.25 * medianMs,
  ).length;
  return {
    count: values.length,
    medianMs: Math.round(medianMs * 100) / 100,
    p95Ms: Math.round(at(0.95) * 100) / 100,
    maxMs: Math.round((sorted.at(-1) ?? 0) * 100) / 100,
    unevenShare: Math.round((off / values.length) * 1000) / 1000,
  };
}
