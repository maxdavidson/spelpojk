import { FRAME_CYCLES, MASTER_CLOCK } from "./geometry";

/**
 * The game's speed: a multiple of the hardware's, or "max", as fast as the device
 * can run the core. Sound plays only at 1x, where the audio ring sets the pace;
 * at any other speed the core makes no audio, which is faster.
 */
export type Speed = 1 | 2 | 5 | 10 | "max";

export const SPEEDS: readonly Speed[] = [1, 2, 5, 10, "max"];

/** The speed as the debug view and the header show it. */
export function speedLabel(speed: Speed): string {
  return speed === "max" ? "max" : `${speed}×`;
}

/** The multiple of hardware speed the pacer runs at: Infinity for max. */
export function speedFactor(speed: Speed): number {
  return speed === "max" ? Infinity : speed;
}

/** The frame rate the hardware runs at: about 59.7275 frames a second. */
const HARDWARE_FPS = MASTER_CLOCK / FRAME_CYCLES;

/**
 * The lock as the views show it: the frame rate it holds, or "free" when unlocked.
 * Away from 1x, the multiple of hardware speed the game is actually running at.
 */
export function lockLabel(
  ticksPerFrame: number,
  speed: Speed,
  framesPerSecond: number,
): string {
  if (speed !== 1) {
    const multiple = framesPerSecond / HARDWARE_FPS;
    // Max has no target, so it always shows the speed it reaches. A fixed speed
    // shows the actual figure only when it falls behind its target.
    if (speed === "max") {
      return multiple > 0 ? `max · ${multiple.toFixed(1)}×` : "max";
    }
    if (multiple > 0 && multiple < speed * 0.95) {
      return `${speedLabel(speed)} · ${multiple.toFixed(1)}×`;
    }
    return speedLabel(speed);
  }
  if (ticksPerFrame === 0.5) {
    return "30Hz";
  }
  return ticksPerFrame > 0 ? "60Hz" : "free";
}

/**
 * The speed as the bar shows it: the actual speed too when a fixed speed falls
 * behind, or at max. The lock at 1x is left to the debug view.
 */
export function speedChip(speed: Speed, framesPerSecond: number): string {
  return speed === 1 ? speedLabel(speed) : lockLabel(0, speed, framesPerSecond);
}
