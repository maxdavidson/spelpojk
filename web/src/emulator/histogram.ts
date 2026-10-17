/**
 * Histograms of frame and audio timing, for the debug view and the lab. A
 * histogram is a list of counts. Bin i counts the values below edges[i] that the
 * bins before it did not take; the last bin counts everything from the last edge up.
 */

/** Intervals in milliseconds: the gaps that show as judder, and as audio underruns. */
export const MS_EDGES: readonly number[] = [
  4, 8, 12, 14, 16, 18, 20, 25, 33, 40, 50, 70, 100, 200,
];

/** Ring fill in frames. */
export const FILL_EDGES: readonly number[] = [
  128, 256, 384, 512, 768, 1024, 1536, 2048, 3072, 4096,
];

/** A histogram with every count at zero. */
export function emptyBins(edges: readonly number[]): number[] {
  return new Array<number>(edges.length + 1).fill(0);
}

/** Count one value into its bin. */
export function addToBin(
  bins: number[],
  edges: readonly number[],
  value: number,
): void {
  let i = 0;
  while (i < edges.length && value >= (edges[i] ?? Number.POSITIVE_INFINITY)) {
    i += 1;
  }
  bins[i] = (bins[i] ?? 0) + 1;
}

/** Bin-by-bin `later - earlier`, never below zero. */
export function histogramDelta(
  later: readonly number[],
  earlier: readonly number[],
): number[] {
  return later.map((count, i) => Math.max(0, count - (earlier[i] ?? 0)));
}

/**
 * The value that the share `p` (0 to 1) of the counts fall at or below, taken as
 * the upper edge of its bin. Null when there are no counts. The last bin has no
 * upper edge, so it reads as infinity.
 */
export function percentile(
  bins: readonly number[],
  edges: readonly number[],
  p: number,
): number | null {
  const total = bins.reduce((sum, count) => sum + count, 0);
  if (total === 0) {
    return null;
  }
  let seen = 0;
  for (let i = 0; i < bins.length; i += 1) {
    seen += bins[i] ?? 0;
    if (seen >= p * total) {
      return edges[i] ?? Number.POSITIVE_INFINITY;
    }
  }
  return null;
}

/** A bin's range as text, such as "8–12", "<4" or "≥200". */
export function binLabel(edges: readonly number[], i: number): string {
  const low = i === 0 ? undefined : edges[i - 1];
  const high = edges[i];
  if (high === undefined) {
    return `≥${low}`;
  }
  if (low === undefined) {
    return `<${high}`;
  }
  return `${low}–${high}`;
}
