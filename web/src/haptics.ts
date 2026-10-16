/**
 * Vibration: the on-screen controls' ticks, and the cartridge's rumble motor.
 *
 * A press ticks through the Vibration API where the browser has it, which is
 * Android. iOS has no such API, so its tick for the on-screen controls comes
 * from a real tap on the `switch` checkbox each pad holds (see TouchControls).
 *
 * Rumble goes to a gamepad's own motor when a connected gamepad has one, and
 * otherwise to the Vibration API. iOS gives a web page neither, so a rumble
 * cartridge there is silent unless a controller with a motor is connected.
 */

/** One tick for a press. */
export function tick(): void {
  if (typeof navigator.vibrate === "function") {
    navigator.vibrate(10);
  }
}

/** How long one rumble effect lasts before the browser stops it, in ms. */
const EFFECT_MS = 1000;
/** How often a running rumble is sent again, so it never lapses while on. */
const RESEND_MS = 500;

/** The vibration motors of the connected gamepads that have one. */
function gamepadMotors(): GamepadHapticActuator[] {
  const motors: GamepadHapticActuator[] = [];
  if (typeof navigator.getGamepads !== "function") {
    return motors;
  }
  for (const pad of navigator.getGamepads()) {
    const motor: GamepadHapticActuator | undefined = pad?.vibrationActuator;
    if (motor) {
      motors.push(motor);
    }
  }
  return motors;
}

/**
 * The cartridge's rumble motor, as the player feels it.
 *
 * The motor is driven on its edges: `set` changes it, and repeating the state it
 * is in does nothing. Both APIs stop by themselves after a duration, so while the
 * motor is on the effect is sent again on a timer, and turning it off cancels it.
 */
export class Rumble {
  #on = false;
  #resend = 0;

  /** Turn the motor on or off. */
  set(on: boolean): void {
    if (on === this.#on) {
      return;
    }
    this.#on = on;
    if (on) {
      this.#drive();
      this.#resend = window.setInterval(() => this.#drive(), RESEND_MS);
    } else {
      window.clearInterval(this.#resend);
      this.#resend = 0;
      this.#stop();
    }
  }

  #drive(): void {
    const motors = gamepadMotors();
    if (motors.length > 0) {
      for (const motor of motors) {
        // A motor that cannot play the effect rejects it, and the game goes on
        // without rumble from that pad.
        motor
          .playEffect("dual-rumble", {
            startDelay: 0,
            duration: EFFECT_MS,
            strongMagnitude: 1,
            weakMagnitude: 1,
          })
          .catch(() => undefined);
      }
    } else if (typeof navigator.vibrate === "function") {
      navigator.vibrate(EFFECT_MS);
    }
  }

  #stop(): void {
    for (const motor of gamepadMotors()) {
      motor.reset().catch(() => undefined);
    }
    if (typeof navigator.vibrate === "function") {
      navigator.vibrate(0);
    }
  }
}
