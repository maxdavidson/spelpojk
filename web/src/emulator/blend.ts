/**
 * The frame blend's modes. The renderer (in the worker) mixes frames by them,
 * and the pause sheet cycles through them. Each mode is a list of weights, the
 * newest frame first; the renderer normalises them over the frames it has.
 */

/** How many emulated frames the blend can mix, the current one included. */
export const BLEND_HISTORY = 8;

/** The modes, in the order the pause sheet cycles through them. */
export const BLEND_MODES: readonly {
  label: string;
  weights: readonly number[];
}[] = [
  { label: "off", weights: [1] },
  { label: "50/50", weights: [0.5, 0.5] },
  // The even frames (0 and 2) and the odd ones (1 and 3) weigh the same, so a
  // sprite that blinks every other frame cancels out. The trail is shorter than
  // a geometric decay's, so the picture stays sharper.
  { label: "30/30/20/20", weights: [0.3, 0.3, 0.2, 0.2] },
];
