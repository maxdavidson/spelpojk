/**
 * The pacing modes, for comparing them on a device. Each mode is three choices:
 * which animation driver sends the ticks, whether the core locks to 60 Hz
 * multiples, and whether the audio ring sets the pace instead of the clock.
 */
export type PacingMode = "auto" | "frame" | "wall" | "timer" | "audio";

export const PACING_MODES: readonly PacingMode[] = [
  "auto",
  "frame",
  "wall",
  "timer",
  "audio",
];

/** The names the debug view's picker shows. */
export const PACING_LABELS: Record<PacingMode, string> = {
  auto: "auto",
  frame: "page frames",
  wall: "wall clock",
  timer: "timer",
  audio: "audio",
};

export const PACING_SETTINGS: Record<
  PacingMode,
  { driver: "auto" | "frame" | "timer"; lock: boolean; audio: boolean }
> = {
  // The page's frames, with the timer taking over when they run slow.
  auto: { driver: "auto", lock: true, audio: false },
  // The page's frames only.
  frame: { driver: "frame", lock: true, audio: false },
  // The page's frames, paced by the wall clock.
  wall: { driver: "frame", lock: false, audio: false },
  // The timer only, paced by the wall clock.
  timer: { driver: "timer", lock: false, audio: false },
  // The audio ring sets the pace; the clock sets the speed.
  audio: { driver: "auto", lock: true, audio: true },
};
