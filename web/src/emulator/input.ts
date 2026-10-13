/**
 * Input: keyboard, gamepad and touch all feed one button mask, so the core
 * never learns where a press came from and any two sources can be held at
 * once (a D-pad held on screen while a keyboard player taps A).
 *
 * Each source owns its own bits. Without that, releasing a key while the
 * on-screen D-pad is held would clear the D-pad's bits too, because both write
 * the same shared mask. Per-source masks are OR'd on read.
 */
import { BUTTONS, type Button, type ButtonMask } from "./buttons";

/**
 * Physical key -> button, keyed by `KeyboardEvent.code`.
 *
 * `code` is the layout-independent identifier ("KeyZ" wherever Z sits), so it
 * is the right key to use for WASD and J/K, which have no fixed meaning on a
 * French AZERTY or a Dvorak board.
 */
const KEY_CODE_MAP: Record<string, Button> = {
  ArrowRight: "Right",
  ArrowLeft: "Left",
  ArrowUp: "Up",
  ArrowDown: "Down",
  KeyD: "Right",
  KeyA: "Left",
  KeyW: "Up",
  KeyS: "Down",
  // Z/X are what every Game Boy emulator uses for B/A; J/K are the alternates
  // that let a left hand stay on the home row.
  KeyZ: "B",
  KeyX: "A",
  KeyJ: "B",
  KeyK: "A",
  Enter: "Start",
  NumpadEnter: "Start",
  Backspace: "Select",
  ShiftRight: "Select",
  ShiftLeft: "Select",
};

/**
 * `KeyboardEvent.key` fallback, lower-cased.
 *
 * This exists because `code` is the newer of the two properties and Safari is
 * the browser that has been slowest to populate it consistently — in some
 * configurations it arrives empty for the letter and modifier keys while the
 * arrow keys still report normally. `key` has been supported everywhere for
 * far longer, so a lookup that falls back to it keeps those keys playable.
 */
const KEY_VALUE_MAP: Record<string, Button> = {
  arrowright: "Right",
  arrowleft: "Left",
  arrowup: "Up",
  arrowdown: "Down",
  d: "Right",
  a: "Left",
  w: "Up",
  s: "Down",
  z: "B",
  x: "A",
  j: "B",
  k: "A",
  enter: "Start",
  backspace: "Select",
  shift: "Select",
};

/**
 * Resolve the button a key event means.
 *
 * Code first, because it is layout-independent; `key` second, because it is
 * the property Safari is most likely to have.
 */
function buttonForKey(event: KeyboardEvent): Button | undefined {
  return (
    KEY_CODE_MAP[event.code] ?? KEY_VALUE_MAP[event.key?.toLowerCase() ?? ""]
  );
}

/** Standard-gamepad button index -> button (XBOX/SDL layout). */
const PAD_MAP: Record<number, Button> = {
  0: "A", // A / cross
  1: "B", // B / circle
  12: "Up", // D-pad
  13: "Down",
  14: "Left",
  15: "Right",
  9: "Start",
  8: "Select",
  4: "B", // LB
  5: "A", // RB
};

/** PAD_MAP as (button index, mask bit) pairs, resolved once rather than per poll. */
const PAD_BITS: ReadonlyArray<readonly [number, number]> = Object.entries(
  PAD_MAP,
).map(([index, button]): [number, number] => [
  Number(index),
  1 << BUTTONS.indexOf(button),
]);

/** How often to look for a pad while none is connected. */
const IDLE_PAD_POLL_MS = 500;

type Source = "keyboard" | "gamepad" | "touch";

export class InputManager {
  private masks: Record<Source, ButtonMask> = {
    keyboard: 0,
    gamepad: 0,
    touch: 0,
  };
  private pressedKeys = new Set<string>();
  private listeners = new Set<(mask: ButtonMask) => void>();
  private padListeners = new Set<(pads: number) => void>();
  /** How many pads were connected at the last poll, for the connect indicator. */
  private padCount = 0;
  /** Animation-frame id of the poll, while a pad is connected. */
  private padFrame = 0;
  /** Timer id of the poll, while none is connected. */
  private padTimer = 0;
  private detachers: Array<() => void> = [];

  /** Begin listening. Returns a disposer that removes every listener. */
  attach(): () => void {
    if (this.detachers.length > 0) return () => this.dispose();

    const onKeyDown = (event: KeyboardEvent) => {      const button = buttonForKey(event);
      if (!button) return;
      // Prevent the page from scrolling on arrow keys and Space-ish keys,
      // which on a phone browser would otherwise fight the game.
      event.preventDefault();
      // Ignore auto-repeat: the button is already held, and a repeat would
      // only churn the mask.
      if (event.repeat) return;
      this.pressedKeys.add(event.code || event.key);
      this.set("keyboard", button, true);
    };
    const onKeyUp = (event: KeyboardEvent) => {
      const button = buttonForKey(event);
      if (!button) return;
      event.preventDefault();
      this.pressedKeys.delete(event.code || event.key);
      this.set("keyboard", button, false);
    };
    // A window that loses focus mid-keypress never sees the keyup, so clear
    // the keyboard mask wholesale on blur. Otherwise the game thinks a button
    // is held forever.
    const onBlur = () => {
      this.pressedKeys.clear();
      this.masks.keyboard = 0;
      this.emit();
    };

    window.addEventListener("keydown", onKeyDown, { passive: false });
    window.addEventListener("keyup", onKeyUp, { passive: false });
    window.addEventListener("blur", onBlur);
    this.detachers.push(() => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("keyup", onKeyUp);
      window.removeEventListener("blur", onBlur);
    });

    // Both are worth listening to *as well as* polling: the events give the UI
    // an instant "a controller appeared" instead of waiting for the next poll,
    // and the poll is still what notices a pad that died.
    const onPadConnect = () => {
      this.pollGamepads();
      this.startGamepadPolling();
    };
    window.addEventListener("gamepadconnected", onPadConnect);
    window.addEventListener("gamepaddisconnected", onPadConnect);
    this.detachers.push(() => {
      window.removeEventListener("gamepadconnected", onPadConnect);
      window.removeEventListener("gamepaddisconnected", onPadConnect);
    });

    this.startGamepadPolling();
    return () => this.dispose();
  }

  dispose(): void {
    for (const detach of this.detachers) detach();
    this.detachers = [];
    this.stopGamepadPolling();
    this.masks.gamepad = 0;
    this.masks.keyboard = 0;
    this.masks.touch = 0;
    this.pressedKeys.clear();
    this.emit();
  }

  /**
   * Poll gamepads: once per animation frame while a pad is connected, and
   * every IDLE_PAD_POLL_MS while none is. Polling (rather than trusting the
   * events alone) is still needed because `gamepaddisconnected` is not fired
   * when a controller is dropped or its batteries die.
   */
  private startGamepadPolling(): void {
    this.stopGamepadPolling();
    const poll = () => {
      this.pollGamepads();
      this.scheduleGamepadPoll(poll);
    };
    this.scheduleGamepadPoll(poll);
  }

  private scheduleGamepadPoll(poll: () => void): void {
    if (this.padCount > 0) {
      this.padFrame = requestAnimationFrame(poll);
    } else {
      this.padTimer = window.setTimeout(poll, IDLE_PAD_POLL_MS);
    }
  }

  private stopGamepadPolling(): void {
    if (this.padFrame !== 0) {
      cancelAnimationFrame(this.padFrame);
      this.padFrame = 0;
    }
    if (this.padTimer !== 0) {
      window.clearTimeout(this.padTimer);
      this.padTimer = 0;
    }
  }

  private pollGamepads(): void {
    if (typeof navigator.getGamepads !== "function") return;
    let mask: ButtonMask = 0;
    let connected = 0;
    // OR every connected pad together: two players can both hold buttons, and
    // taking only pads[0] would silently ignore a second controller that the
    // browser reports first.
    for (const pad of navigator.getGamepads()) {
      if (!pad) continue;
      connected += 1;
      for (const [index, bit] of PAD_BITS) {
        if (pad.buttons[index]?.pressed) mask |= bit;
      }
      // Analog sticks drive the D-pad too: most mobile controllers map them
      // to axes rather than to hat buttons.
      const [x = 0, y = 0] = pad.axes;
      if (x < -0.4) mask |= 1 << BUTTONS.indexOf("Left");
      if (x > 0.4) mask |= 1 << BUTTONS.indexOf("Right");
      if (y < -0.4) mask |= 1 << BUTTONS.indexOf("Up");
      if (y > 0.4) mask |= 1 << BUTTONS.indexOf("Down");
    }
    if (connected !== this.padCount) {
      this.padCount = connected;
      for (const listener of this.padListeners) listener(connected);
    }
    if (mask !== this.masks.gamepad) {
      this.masks.gamepad = mask;
      this.emit();
    }
  }

  /** Called by the touch layer when a pointer goes down or up. */
  setTouch(button: Button, pressed: boolean): void {
    this.set("touch", button, pressed);
  }

  private set(source: Source, button: Button, pressed: boolean): void {
    const index = BUTTONS.indexOf(button);
    if (index < 0) return;
    const bit = 1 << index;
    const next = pressed
      ? this.masks[source] | bit
      : this.masks[source] & ~bit;
    if (next === this.masks[source]) return;
    this.masks[source] = next;
    this.emit();
  }

  private emit(): void {
    const mask =
      this.masks.keyboard | this.masks.gamepad | this.masks.touch;
    for (const listener of this.listeners) listener(mask);
  }

  /** Subscribe to mask changes. Returns an unsubscribe function. */
  onChange(listener: (mask: ButtonMask) => void): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  /**
   * Subscribe to gamepad connect/disconnect. Delivered with the current count
   * of connected pads so the UI can show whether a controller is live.
   */
  onPadsChange(listener: (pads: number) => void): () => void {
    this.padListeners.add(listener);
    return () => this.padListeners.delete(listener);
  }

  /** Controllers connected right now. */
  get connectedPads(): number {
    return this.padCount;
  }

  /** Current combined mask, read on demand (e.g. on gamepad attach). */
  get mask(): ButtonMask {
    return this.masks.keyboard | this.masks.gamepad | this.masks.touch;
  }
}
