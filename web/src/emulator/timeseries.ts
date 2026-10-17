/**
 * Timed values, for the debug view's charts and the lab's report. Each side keeps
 * its own clock: `t` is in milliseconds on the clock of the side that measured the
 * value, so a chart reads its own series against its own newest point.
 */

/** One measurement: when it was taken, and its value. */
export interface Sample {
  t: number;
  v: number;
}

/** The series kept: frame gaps, audio timer gaps, and the ring's fill. */
export type SeriesKey = "present" | "audioTimer" | "fill" | "raf" | "timer";

export const SERIES_KEYS: readonly SeriesKey[] = [
  "present",
  "audioTimer",
  "fill",
  "raf",
  "timer",
];

/** How much history is kept, in milliseconds. */
export const HISTORY_MS = 40_000;

/** Append points in time order, and drop what is older than the history window. */
export function appendHistory(
  history: Sample[],
  points: readonly Sample[],
): void {
  for (const point of points) {
    history.push(point);
  }
  const newest = history.at(-1)?.t ?? 0;
  let drop = 0;
  while (
    drop < history.length &&
    newest - (history[drop]?.t ?? newest) > HISTORY_MS
  ) {
    drop += 1;
  }
  if (drop > 0) {
    history.splice(0, drop);
  }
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
