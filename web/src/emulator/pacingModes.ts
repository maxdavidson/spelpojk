/**
 * The pacing modes. "audio" is the audio ring setting the pace, with the lock to
 * 60 Hz multiples on. "auto" is the page's frames, with the timer taking over when
 * they run slow, kept as the reference the audio mode is compared against.
 */
export type PacingMode = "auto" | "audio";

export const PACING_MODES: readonly PacingMode[] = ["auto", "audio"];

/** The names the debug view's picker shows. */
export const PACING_LABELS: Record<PacingMode, string> = {
  auto: "auto",
  audio: "audio",
};

export const PACING_SETTINGS: Record<
  PacingMode,
  { lock: boolean; audio: boolean }
> = {
  // The page's frames, with the timer taking over when they run slow.
  auto: { lock: true, audio: false },
  // The audio ring sets the pace; the clock sets the speed.
  audio: { lock: true, audio: true },
};
