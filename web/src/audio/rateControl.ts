/**
 * Dynamic rate control: a small trim on the resampler's clock that holds the
 * sample ring near its target fill.
 *
 * The clock already matches the host's game rate, so the output is 44.1 kHz per
 * second of the host's time. What is left is the audio device's own clock, which
 * is never exactly 44.1 kHz, and any drift the rate measurement has. The trim
 * absorbs those with a proportional and an integral term. It is capped at half a
 * percent.
 *
 * The fill is read at each display tick, and the display's timing jitter shows in
 * it, a few hundred frames either way. So the fill is averaged over about a
 * second before it steers the clock. Steering on each reading moved the clock
 * every tick, which is heard as a wobble in the pitch.
 */

/** The largest trim either way: half a percent. */
const MAX_TRIM = 0.005;
/** Trim per frame of error, the proportional part. */
const GAIN_P = 1e-6;
/** Trim per frame of error and per update, the integral part. */
const GAIN_I = 5e-9;
/** Weight of each new reading in the average: about one second at 60 ticks. */
const SMOOTHING = 1 / 60;

function clamp(value: number, limit: number): number {
  return Math.min(limit, Math.max(-limit, value));
}

export class RateControl {
  readonly #target: number;
  #average: number | null = null;
  #integral = 0;

  /** `target` is the fill, in frames, that the ring should hold. */
  constructor(target: number) {
    this.#target = target;
  }

  /**
   * The trim to apply to the clock, given the ring's fill in frames. Above
   * target the producer is too fast, so the trim is negative: a higher clock
   * makes fewer samples per second of the host's time.
   */
  update(fill: number): number {
    this.#average =
      this.#average === null
        ? fill
        : this.#average + SMOOTHING * (fill - this.#average);
    const error = this.#average - this.#target;
    this.#integral = clamp(this.#integral + GAIN_I * error, MAX_TRIM);
    return -clamp(GAIN_P * error + this.#integral, MAX_TRIM);
  }
}
