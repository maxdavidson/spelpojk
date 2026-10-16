/**
 * The frame blend's modes. The renderer (in the worker) mixes frames by them,
 * and the pause sheet cycles through them. Each mode is a list of weights, the
 * newest frame first; the renderer normalises them over the frames it has.
 */

/** How many emulated frames the blend can mix, the current one included. */
export const BLEND_HISTORY = 8;

/**
 * Weights for a decay: each frame counts `share` times the one after it. A
 * `share` of 0.35 keeps a frame at 65% of the one before, so the trail fades
 * over a few frames.
 */
export function decayWeights(share: number, frames: number): number[] {
  return Array.from({ length: frames }, (_, k) => share * (1 - share) ** k);
}

/** The modes, in the order the pause sheet cycles through them. */
export const BLEND_MODES: readonly {
  label: string;
  weights: readonly number[];
}[] = [
  { label: "off", weights: [1] },
  { label: "50/50", weights: [0.5, 0.5] },
  { label: "decay", weights: decayWeights(0.35, BLEND_HISTORY) },
];
