/**
 * Screen geometry and clock constants, fixed by the hardware. Kept apart from
 * the host so the emulator worker can import them without pulling in React's
 * side of the emulator.
 */

/** Screen geometry, fixed by hardware. */
export const SCREEN_WIDTH = 160;
export const SCREEN_HEIGHT = 144;

/**
 * The Game Boy's master clock: 1 T-cycle per dot at 4.194304 MHz.
 * (Pan Docs "Clock speeds".)
 */
export const MASTER_CLOCK = 4_194_304;

/**
 * T-cycles in one frame: 154 lines of 456 dots, 144 of them visible. The frame
 * is 59.7275 per second at the master clock; (Pan Docs "LCD Status").
 */
export const FRAME_CYCLES = 70_224;

/**
 * Longest catch-up allowed, in emulated milliseconds. After a stall — a GC
 * pause, a tab that was hidden, a phone that locked — the elapsed time since
 * the last tick can be seconds. Running all of it at once would freeze the
 * game for that long, so the time counted per tick is capped and the game
 * resumes slightly behind real time instead.
 */
export const MAX_CATCHUP_MS = 100;
