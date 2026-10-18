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
/**
 * How far a tick's interval may sit from the locked tick period, as a share, and
 * still be paid the locked share of a frame. Outside it, the tick is paid its
 * wall-clock time, so a timer that took over the ticks, or a display that has
 * just changed rate, does not run the game fast or slow while the lock is held.
 */
const TICK_TOLERANCE = 0.25;

/**
 * The ticks per frame a measured rate locks to: 0.5 at 30 Hz (two frames a tick),
 * 1 at 60 Hz, 2 at 120 Hz. 0 when the rate is none of them.
 */
const LOCKABLE_TICKS_PER_FRAME = [0.5, 1, 2, 3, 4];

function lockFor(hz: number): number {
  for (const ticks of LOCKABLE_TICKS_PER_FRAME) {
    if (Math.abs(hz / (60 * ticks) - 1) < LOCK_TOLERANCE) {
      return ticks;
    }
  }
  return 0;
}

export class Pacer {
  /** Timestamp of the previous tick, or 0 before the first one. */
  #last = 0;
  /** Cycles owed but not yet run: the fraction left over from the last tick. */
  #debt = 0;
  /** Cycles run past the budget, to be given back on the next tick. */
  #overshoot = 0;
  /** Whether the game may lock to a display's 60 Hz multiple. */
  #lockEnabled = true;
  /** The multiple of hardware speed the game runs at: Infinity for as fast as possible. */
  #speed = 1;
  /** Recent tick intervals, in milliseconds. */
  readonly #intervals: number[] = [];
  /** Scratch the intervals are sorted in, so a tick finds the median without allocating. */
  readonly #sorted = new Float64Array(RATE_SAMPLES);
  /**
   * Ticks per frame while locked: 1 at 60 Hz, 2 at 120 Hz, and 0.5 at 30 Hz, where
   * each tick is two game frames. 0 when not locked.
   */
  #ticksPerFrame = 0;
  /** The measured refresh rate, in Hz; 0 until it is measured. */
  #hz = 0;
  /** The lock the latest measurement points at (0 for none), and for how long. */
  #candidate = 0;
  #candidateMs = 0;
  /** Whether the latest tick was paid the locked share of a frame. */
  #lockedTick = false;

  /**
   * Forget the previous tick. Called when the game starts, so the time spent
   * paused is not paid back as a burst of catch-up. The measured refresh rate
   * is kept: the display does not change when the game pauses.
   */
  reset(): void {
    this.#last = 0;
    this.#debt = 0;
    this.#overshoot = 0;
    this.#lockedTick = false;
  }

  /**
   * The T-cycles per second the game is running at: the frame rate times the
   * frame length while the latest tick kept the lock, the hardware clock
   * otherwise.
   */
  get cyclesPerSecond(): number {
    // Locked, the game runs at exactly 60 fps: the nominal rate, not the measured
    // tick rate, which wobbles with the ticks and would shift the audio's pitch.
    if (this.#ticksPerFrame > 0) {
      return FRAME_CYCLES * 60;
    }
    return Number.isFinite(this.#speed)
      ? MASTER_CLOCK * this.#speed
      : MASTER_CLOCK;
  }

  /** Run at this multiple of hardware speed; Infinity runs as fast as possible. */
  setSpeed(factor: number): void {
    this.#speed = factor;
    this.#debt = 0;
  }

  /** Whether the latest tick was paid the locked share of a frame. */
  get lockedTick(): boolean {
    return this.#lockedTick;
  }

  /** Turn the lock to 60 Hz multiples on or off; off drops any lock at once. */
  setLock(enabled: boolean): void {
    this.#lockEnabled = enabled;
    if (!enabled) {
      this.#ticksPerFrame = 0;
      this.#candidate = 0;
      this.#candidateMs = 0;
    }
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
    this.#lockedTick = this.#onLock(interval);
    if (this.#lockedTick) {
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
    this.#debt += (elapsed / 1000) * MASTER_CLOCK * this.#speed;
    const owed = Math.floor(this.#debt);
    this.#debt -= owed;
    return owed;
  }

  /** Whether a tick at this interval keeps the locked pace. */
  #onLock(interval: number): boolean {
    if (this.#ticksPerFrame === 0 || interval <= 0) {
      return false;
    }
    const period = 1000 / (60 * this.#ticksPerFrame);
    return Math.abs(interval / period - 1) < TICK_TOLERANCE;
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
    // The median finds the typical interval, and the mean of the intervals near
    // it gives the rate. A timestamp resolution of a millisecond makes the
    // median of 16 ms ticks read 16 or 17, which is 6% apart. The mean is not
    // thrown off that way, and one long stall is left out of it.
    // A typed array sorts numerically, in place.
    const sorted = this.#sorted;
    sorted.set(this.#intervals);
    sorted.sort();
    const median = sorted[sorted.length >> 1] ?? interval;
    let sum = 0;
    let count = 0;
    for (const value of this.#intervals) {
      if (Math.abs(value / median - 1) <= TICK_TOLERANCE) {
        sum += value;
        count += 1;
      }
    }
    const hz = count > 0 ? (1000 * count) / sum : 0;
    this.#hz = hz;
    const candidate = this.#lockEnabled ? lockFor(hz) : 0;
    if (candidate === this.#candidate) {
      // A stall is counted up to one catch-up's worth, so one long stall cannot
      // complete a hold on its own.
      this.#candidateMs += Math.min(interval, MAX_CATCHUP_MS);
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
