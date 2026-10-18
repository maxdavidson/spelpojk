/**
 * The latest debug stats, and the recent history of each timed series, kept on the
 * page for the debug view. Every publish makes a new snapshot object, with new
 * arrays, and never changes the ones already published: React reads the snapshot
 * through the store hook, so it sees each change.
 */
import type { DebugStats } from "./debugStats";
import {
  appendHistory,
  SERIES_KEYS,
  type Sample,
  type SeriesKey,
} from "./timeseries";

export interface StoreSnapshot {
  readonly stats: DebugStats | null;
  readonly history: Readonly<Record<SeriesKey, readonly Sample[]>>;
}

const empty: StoreSnapshot = {
  stats: null,
  history: {
    present: [],
    audioTimer: [],
    fill: [],
    raf: [],
    timer: [],
    shown: [],
    step: [],
    speed: [],
  },
};

let snapshot: StoreSnapshot = empty;
const listeners = new Set<() => void>();

export function publishStats(stats: DebugStats): void {
  const history = Object.fromEntries(
    SERIES_KEYS.map((key) => [
      key,
      appendHistory(
        snapshot.history[key],
        stats.points[key],
        key === "audioTimer",
      ),
    ]),
  ) as Record<SeriesKey, Sample[]>;
  snapshot = { stats, history };
  for (const listener of listeners) {
    listener();
  }
}

/** The latest snapshot. A new object after every publish. */
export function getSnapshot(): StoreSnapshot {
  return snapshot;
}

export function getStats(): DebugStats | null {
  return snapshot.stats;
}

/** The recent points of one series, oldest first, as of the latest publish. */
export function getHistory(key: SeriesKey): readonly Sample[] {
  return snapshot.history[key];
}

export function subscribeStats(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
