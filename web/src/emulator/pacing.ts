/**
 * The emulator's clock: how many T-cycles each display tick is due.
 *
 * When the display is a whole multiple of 60 Hz (60, 120), a tick is a fixed
 * share of one game frame, so the game runs at exactly 60 frames per second and
 * every frame is shown for the same number of ticks. Otherwise the game follows
 * the wall clock at the hardware's 59.7275 frames per second, as before.
 *
 * Either way the core runs whole instructions, so each tick can run a little
 * past its budget. That overshoot is credited back against the next tick, so the
 * frame boundaries stay where the clock puts them.
 */
import { FRAME_CYCLES, MASTER_CLOCK, MAX_CATCHUP_MS } from "./geometry";

/** Tick intervals kept to measure the display's refresh rate. */
const RATE_SAMPLES = 60;
/**
 * How far the measured refresh rate may sit from a whole multiple of 60 Hz,
 * as a share, and still be followed frame for frame.
 */
const LOCK_TOLERANCE = 0.02;
/**
 * How long the measured rate must hold before the game follows it: a lock is
 * entered after 2 s of a 60 Hz multiple, and left only after 3 s away from one.
 * A display that briefly changes rate, as an adaptive one can, would otherwise
 * switch the game between the two clocks, and each switch shifts the pitch.
 */
const ENTER_MS = 2000;
const EXIT_MS = 3000;

export class Pacer {
  /** Timestamp of the previous tick, or 0 before the first one. */
  #last = 0;
  /** Cycles owed but not yet run: the fraction left over from the last tick. */
  #debt = 0;
  /** Cycles run past the budget, to be given back on the next tick. */
  #overshoot = 0;
  /** Recent tick intervals, in milliseconds. */
  readonly #intervals: number[] = [];
  /** Ticks per frame while the display is locked to 60 Hz; 0 when not locked. */
  #ticksPerFrame = 0;
  /** The measured refresh rate, in Hz; 0 until it is measured. */
  #hz = 0;
  /** The lock the latest measurement points at (0 for none), and for how long. */
  #candidate = 0;
  #candidateMs = 0;

  /**
   * Forget the previous tick. Called when the game starts, so the time spent
   * paused is not paid back as a burst of catch-up. The measured refresh rate
   * is kept: the display does not change when the game pauses.
   */
  reset(): void {
    this.#last = 0;
    this.#debt = 0;
    this.#overshoot = 0;
  }

  /**
   * The T-cycles per second the game is running at: the frame rate times the
   * frame length while locked, the hardware clock otherwise.
   */
  get cyclesPerSecond(): number {
    if (this.#ticksPerFrame > 0 && this.#hz > 0) {
      return (FRAME_CYCLES * this.#hz) / this.#ticksPerFrame;
    }
    return MASTER_CLOCK;
  }

  /** The measured display refresh rate, in Hz; 0 until it is measured. */
  get refreshHz(): number {
    return this.#hz;
  }

  /** Display ticks per frame while locked to 60 Hz; 0 when not locked. */
  get ticksPerFrame(): number {
    return this.#ticksPerFrame;
  }

  /**
   * T-cycles to run at `now` (a `requestAnimationFrame` timestamp). The first
   * tick only sets the origin: with no previous timestamp there is no elapsed
   * time, and inventing some would run the game instantly.
   */
  owed(now: number): number {
    const cycles = this.#due(now);
    const credited = Math.min(cycles, this.#overshoot);
    this.#overshoot -= credited;
    return cycles - credited;
  }

  /** Record that `advanced` cycles ran against an `owed` budget. */
  ran(owed: number, advanced: number): void {
    this.#overshoot += Math.max(0, advanced - owed);
  }

  #due(now: number): number {
    if (this.#last === 0) {
      this.#last = now;
      return 0;
    }
    const interval = now - this.#last;
    this.#last = now;
    this.#measure(interval);
    if (this.#ticksPerFrame > 0) {
      return FRAME_CYCLES / this.#ticksPerFrame;
    }

    // A clock that jumps backwards (the OS correcting it, a resumed device)
    // would otherwise subtract cycles and stall the game.
    if (interval <= 0) {
      return 0;
    }
    const elapsed = Math.min(interval, MAX_CATCHUP_MS);
    // A 60 Hz tick owes about 69 905 T-cycles, a little under one frame. The
    // total follows the master clock, not the display.
    this.#debt += (elapsed / 1000) * MASTER_CLOCK;
    const owed = Math.floor(this.#debt);
    this.#debt -= owed;
    return owed;
  }

  /** Update the lock from the median tick interval, once there are enough. */
  #measure(interval: number): void {
    if (interval <= 0) {
      return;
    }
    this.#intervals.push(interval);
    if (this.#intervals.length > RATE_SAMPLES) {
      this.#intervals.shift();
    }
    if (this.#intervals.length < RATE_SAMPLES) {
      return;
    }
    const sorted = [...this.#intervals].sort((a, b) => a - b);
    const median = sorted[sorted.length >> 1] ?? interval;
    const hz = 1000 / median;
    this.#hz = hz;
    const ticks = Math.round(hz / 60);
    const matches =
      ticks >= 1 && Math.abs(hz / (60 * ticks) - 1) < LOCK_TOLERANCE;
    const candidate = matches ? ticks : 0;
    if (candidate === this.#candidate) {
      this.#candidateMs += interval;
    } else {
      this.#candidate = candidate;
      this.#candidateMs = 0;
    }
    // Change the lock only once the new reading has held for long enough.
    const needed = candidate === 0 ? EXIT_MS : ENTER_MS;
    if (candidate !== this.#ticksPerFrame && this.#candidateMs >= needed) {
      this.#ticksPerFrame = candidate;
    }
  }
}
