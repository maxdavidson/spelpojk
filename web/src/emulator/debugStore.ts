/**
 * The latest debug stats, kept on the page so the debug view can read them
 * without the rest of the app re-rendering several times a second.
 */
import type { DebugStats } from "./debugStats";

let latest: DebugStats | null = null;
const listeners = new Set<() => void>();

export function publishStats(stats: DebugStats): void {
  latest = stats;
  for (const listener of listeners) {
    listener();
  }
}

export function getStats(): DebugStats | null {
  return latest;
}

export function subscribeStats(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
