/**
 * The latest debug stats, kept on the page so the debug view can read them
 * without the rest of the app re-rendering several times a second. The timed
 * values are kept here too, for the time charts.
 */
import type { DebugStats } from "./debugStats";
import {
  appendHistory,
  SERIES_KEYS,
  type Sample,
  type SeriesKey,
} from "./timeseries";

let latest: DebugStats | null = null;
const listeners = new Set<() => void>();
const history: Record<SeriesKey, Sample[]> = {
  present: [],
  audioTimer: [],
  fill: [],
  raf: [],
  timer: [],
};

export function publishStats(stats: DebugStats): void {
  for (const key of SERIES_KEYS) {
    appendHistory(history[key], stats.points[key]);
  }
  latest = stats;
  for (const listener of listeners) {
    listener();
  }
}

export function getStats(): DebugStats | null {
  return latest;
}

/** The recent points of one series, oldest first. */
export function getHistory(key: SeriesKey): readonly Sample[] {
  return history[key];
}

export function subscribeStats(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
