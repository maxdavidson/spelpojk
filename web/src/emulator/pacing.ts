/**
 * The emulator's clock: turns wall-clock time into master clocks owed.
 *
 * The game runs at the hardware rate, not at the display's, so every tick
 * converts the elapsed time since the last one into T-cycles and runs exactly
 * that much. Whatever a tick owes less than one cycle carries to the next.
 */
import { MASTER_CLOCK, MAX_CATCHUP_MS } from "./geometry";

export class Pacer {
  /** Timestamp of the previous tick, or 0 before the first one. */
  #last = 0;
  /** Cycles owed but not yet run: the fraction left over from the last tick. */
  #debt = 0;

  /**
   * Forget the previous tick. Called when the game starts, so the time spent
   * paused is not paid back as a burst of catch-up.
   */
  reset(): void {
    this.#last = 0;
    this.#debt = 0;
  }

  /**
   * T-cycles owed at `now` (a `requestAnimationFrame` timestamp). The first
   * tick only sets the origin: with no previous timestamp there is no elapsed
   * time, and inventing some would run the game instantly.
   */
  owed(now: number): number {
    if (this.#last === 0) {
      this.#last = now;
      return 0;
    }
    let elapsed = now - this.#last;
    this.#last = now;
    // A clock that jumps backwards (the OS correcting it, a resumed device)
    // would otherwise subtract cycles and stall the game.
    if (elapsed <= 0) {
      return 0;
    }
    if (elapsed > MAX_CATCHUP_MS) {
      elapsed = MAX_CATCHUP_MS;
    }

    // A 60 Hz tick owes about 69 905 T-cycles, a little under one frame. The
    // total follows the master clock, so the game runs at 59.7275 frames per
    // second, the hardware rate, and not at 60.
    this.#debt += (elapsed / 1000) * MASTER_CLOCK;
    const owed = Math.floor(this.#debt);
    this.#debt -= owed;
    return owed;
  }
}
