/**
 * A short vibration for a press, where the browser has the Vibration API.
 *
 * iOS has no such API, and its tick for the on-screen controls is not made
 * here: it comes from a real tap on the `switch` checkbox each pad holds (see
 * TouchControls). So this covers Android only.
 */

/** One tick for a press. */
export function tick(): void {
  if (typeof navigator.vibrate === "function") {
    navigator.vibrate(10);
  }
}
