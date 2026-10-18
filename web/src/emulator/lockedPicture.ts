/**
 * Which frame a locked, audio-paced picture shows on each display tick.
 *
 * The audio timer makes frames in bursts, so the newest frame at a tick wanders by
 * a frame or so. Following it would step the picture by 1, 2 or 3 frames at 30 Hz.
 * Instead the picture moves on by the lock's step each display period: 2 frames at
 * 30 Hz, 1 at 60 Hz and half a frame at 120 Hz. A missed period moves it on by its
 * frames too. Only when the newest frame drifts out of bounds does the picture
 * slip by one frame: on, when it lags too far, or back, when its frame is not made
 * yet.
 */

/** Frames the picture starts behind the newest. */
export const LOCKED_RESERVE = 2;
/** Frames behind the newest below which the picture holds one back. */
export const LOCKED_LAG_MIN = 0;
/** Frames behind the newest past which the picture skips one to catch up. */
export const LOCKED_LAG_MAX = 4;

export class LockedPicture {
  /** The frame number the picture is due to show; -1 until the first tick. */
  #target = -1;

  /** Start again from the newest frame on the next tick. */
  reset(): void {
    this.#target = -1;
  }

  /**
   * The frame number due at this tick. `newest` is the newest frame made,
   * `intervalMs` the time since the previous tick (0 for none), and
   * `ticksPerFrame` the lock: 0.5 at 30 Hz, 1 at 60 Hz, 2 at 120 Hz.
   */
  due(newest: number, intervalMs: number, ticksPerFrame: number): number {
    const framesPerTick = 1 / ticksPerFrame;
    if (this.#target < 0) {
      this.#target = Math.max(0, newest - LOCKED_RESERVE);
    } else {
      const periodMs = 1000 / (60 * ticksPerFrame);
      const periods =
        intervalMs > 0 ? Math.max(1, Math.round(intervalMs / periodMs)) : 1;
      this.#target += periods * framesPerTick;
    }
    // Out of bounds, the picture slips by one frame, back towards the reserve.
    const lag = newest - this.#target;
    if (lag > LOCKED_LAG_MAX) {
      this.#target += 1;
    } else if (lag < LOCKED_LAG_MIN) {
      this.#target = Math.min(this.#target - 1, newest);
    }
    return Math.floor(this.#target);
  }
}
