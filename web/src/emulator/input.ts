/**
 * Input: keyboard, gamepad and touch all feed one button mask, so the core
 * never learns where a press came from and any two sources can be held at
 * once (a D-pad held on screen while a keyboard player taps A).
 *
 * Each source owns its own bits. Without that, releasing a key while the
 * on-screen D-pad is held would clear the D-pad's bits too, because both write
 * the same shared mask. Per-source masks are OR'd on read.
 */
import { Button, type ButtonMask } from "./buttons";

/**
 * Physical key -> button, keyed by `KeyboardEvent.code`.
 *
 * `code` is the layout-independent identifier ("KeyZ" wherever Z sits), so it
 * is the right key to use for WASD and J/K, which have no fixed meaning on a
 * French AZERTY or a Dvorak board.
 */
const KEY_CODE_MAP: Record<string, Button> = {
  ArrowRight: Button.Right,
  ArrowLeft: Button.Left,
  ArrowUp: Button.Up,
  ArrowDown: Button.Down,
  KeyD: Button.Right,
  KeyA: Button.Left,
  KeyW: Button.Up,
  KeyS: Button.Down,
  // Z/X are what every Game Boy emulator uses for B/A; J/K are the alternates
  // that let a left hand stay on the home row.
  KeyZ: Button.B,
  KeyX: Button.A,
  KeyJ: Button.B,
  KeyK: Button.A,
  Enter: Button.Start,
  NumpadEnter: Button.Start,
  Backspace: Button.Select,
  ShiftRight: Button.Select,
  ShiftLeft: Button.Select,
};

/**
 * `KeyboardEvent.key` fallback, lower-cased. It is consulted only when `code`
 * has no mapping, which is the case for events where the browser leaves `code`
 * empty. `key` depends on the keyboard layout, so these are the letters a
 * QWERTY player would press.
 */
const KEY_VALUE_MAP: Record<string, Button> = {
  arrowright: Button.Right,
  arrowleft: Button.Left,
  arrowup: Button.Up,
  arrowdown: Button.Down,
  d: Button.Right,
  a: Button.Left,
  w: Button.Up,
  s: Button.Down,
  z: Button.B,
  x: Button.A,
  j: Button.B,
  k: Button.A,
  enter: Button.Start,
  backspace: Button.Select,
  shift: Button.Select,
};

/** Elements that act on the keys pressed while they have focus. */
const CONTROL_SELECTOR = "button, a, input, select, textarea, summary";

/** Keys that press a focused control, so they are not game keys while one has focus. */
const ACTIVATING_KEYS = new Set(["Enter", " "]);

/**
 * True when a key event's target is a control that takes keys for itself, so
 * Enter or Space presses the control rather than meaning a game button.
 */
function isFocusedControl(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) {
    return false;
  }
  return target.isContentEditable || target.closest(CONTROL_SELECTOR) !== null;
}

/**
 * Resolve the button a key event means.
 *
 * Code first, because it is layout-independent; `key` second, for events where
 * `code` gives no answer.
 */
function buttonForKey(event: KeyboardEvent): Button | undefined {
  return (
    KEY_CODE_MAP[event.code] ?? KEY_VALUE_MAP[event.key?.toLowerCase() ?? ""]
  );
}

/** Standard-gamepad button index -> button (XBOX/SDL layout). */
const PAD_MAP: Record<number, Button> = {
  0: Button.A, // A / cross
  1: Button.B, // B / circle
  12: Button.Up, // D-pad
  13: Button.Down,
  14: Button.Left,
  15: Button.Right,
  9: Button.Start,
  8: Button.Select,
  4: Button.B, // LB
  5: Button.A, // RB
};

/** PAD_MAP as (button index, mask bit) pairs, resolved once, not per poll. */
const PAD_BITS: ReadonlyArray<readonly [number, number]> = Object.entries(
  PAD_MAP,
).map(([index, button]): [number, number] => [Number(index), 1 << button]);

/** Analog-stick deflection past which a direction counts as pressed. */
const STICK_THRESHOLD = 0.4;
const STICK_LEFT = 1 << Button.Left;
const STICK_RIGHT = 1 << Button.Right;
const STICK_UP = 1 << Button.Up;
const STICK_DOWN = 1 << Button.Down;

/** How often to look for a pad while none is connected. */
const IDLE_PAD_POLL_MS = 500;

/**
 * The shortest press the game is given: three frames. A game reads the buttons
 * once a frame or every other, so it would miss a press that is over sooner. A
 * remote browser sends a tap that way, its press and release together, and so
 * does assistive software.
 */
const MIN_PRESS_MS = 50;

type Source = "keyboard" | "gamepad" | "touch";

export class InputManager {
  #masks: Record<Source, ButtonMask> = {
    keyboard: 0,
    gamepad: 0,
    touch: 0,
  };
  /** When each button last went down, by source and button. */
  #pressedAt = new Map<string, number>();
  /** Timers of the releases held back to MIN_PRESS_MS, by the same key. */
  #lateReleases = new Map<string, number>();
  #listeners = new Set<(mask: ButtonMask) => void>();
  #padListeners = new Set<(pads: number) => void>();
  #physicalListeners = new Set<() => void>();
  /** Pads connected at the last poll, for the connect indicator. */
  #padCount = 0;
  /** Animation-frame id of the poll, while a pad is connected. */
  #padFrame = 0;
  /** Timer id of the poll, while none is connected. */
  #padTimer = 0;
  #detachers: Array<() => void> = [];

  /** Begin listening. Returns a disposer that removes every listener. */
  attach(): () => void {
    if (this.#detachers.length > 0) {
      return () => this.dispose();
    }

    const onKeyDown = (event: KeyboardEvent) => {
      // Enter and Space press a focused control. Other keys still drive the game
      // while a control has focus, so arrows work after a menu tap.
      if (ACTIVATING_KEYS.has(event.key) && isFocusedControl(event.target)) {
        return;
      }
      // Game keys only while a game is attached. The app subscribes to the mask
      // while a game runs and drops that subscription when the game is left, so
      // a subscriber is what marks a game as attached.
      if (this.#listeners.size === 0) {
        return;
      }
      // While Cmd is down, macOS never sends the keyup of a letter key, so the
      // keys held as it goes down are let go now, or they would stick.
      if (event.key === "Meta") {
        this.#releaseKeyboard();
        return;
      }
      // A shortcut (Cmd+S, Ctrl+W) belongs to the browser, not to the game.
      if (event.ctrlKey || event.metaKey || event.altKey) {
        return;
      }
      const button = buttonForKey(event);
      // Button.Right is 0, so test for "no mapping", not for falsy.
      if (button === undefined) {
        return;
      }
      // Prevent the page from scrolling on arrow keys and Space-ish keys,
      // which on a phone browser would otherwise fight the game.
      event.preventDefault();
      // Ignore auto-repeat: the button is already held, and a repeat would
      // only churn the mask.
      if (event.repeat) {
        return;
      }
      this.#set("keyboard", button, true);
      this.#emitPhysical();
    };
    const onKeyUp = (event: KeyboardEvent) => {
      const button = buttonForKey(event);
      if (button === undefined) {
        return;
      }
      event.preventDefault();
      this.#set("keyboard", button, false);
    };
    // A window that loses focus mid-keypress never sees the keyup, so clear
    // the keyboard mask wholesale on blur. Otherwise the game thinks a button
    // is held forever.
    const onBlur = () => this.#releaseKeyboard();

    window.addEventListener("keydown", onKeyDown, { passive: false });
    window.addEventListener("keyup", onKeyUp, { passive: false });
    window.addEventListener("blur", onBlur);
    this.#detachers.push(() => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("keyup", onKeyUp);
      window.removeEventListener("blur", onBlur);
    });

    // Both are worth listening to *as well as* polling: the events give the UI
    // an instant "a controller appeared" instead of waiting for the next poll,
    // and the poll is still what notices a pad that died.
    const onPadConnect = () => {
      this.#pollGamepads();
      this.#startGamepadPolling();
    };
    window.addEventListener("gamepadconnected", onPadConnect);
    window.addEventListener("gamepaddisconnected", onPadConnect);
    this.#detachers.push(() => {
      window.removeEventListener("gamepadconnected", onPadConnect);
      window.removeEventListener("gamepaddisconnected", onPadConnect);
    });

    this.#startGamepadPolling();
    return () => this.dispose();
  }

  dispose(): void {
    for (const detach of this.#detachers) {
      detach();
    }
    this.#detachers = [];
    this.#stopGamepadPolling();
    this.#masks.gamepad = 0;
    this.#masks.keyboard = 0;
    this.#masks.touch = 0;
    this.#emit();
  }

  /**
   * Poll gamepads: once per animation frame while a pad is connected, and
   * every IDLE_PAD_POLL_MS while none is. Polling (rather than trusting the
   * events alone) is still needed because `gamepaddisconnected` is not fired
   * when a controller is dropped or its batteries die.
   */
  #startGamepadPolling(): void {
    this.#stopGamepadPolling();
    const poll = () => {
      this.#pollGamepads();
      this.#scheduleGamepadPoll(poll);
    };
    this.#scheduleGamepadPoll(poll);
  }

  /**
   * Arm the next poll. The rate follows the pad count as the poll just
   * measured it, so a pad that appears or disappears changes the cadence on
   * the very next poll.
   */
  #scheduleGamepadPoll(poll: () => void): void {
    if (this.#padCount > 0) {
      this.#padFrame = requestAnimationFrame(poll);
    } else {
      this.#padTimer = window.setTimeout(poll, IDLE_PAD_POLL_MS);
    }
  }

  /** Cancel whichever poll is armed: the animation-frame one or the timer. */
  #stopGamepadPolling(): void {
    if (this.#padFrame !== 0) {
      cancelAnimationFrame(this.#padFrame);
      this.#padFrame = 0;
    }
    if (this.#padTimer !== 0) {
      window.clearTimeout(this.#padTimer);
      this.#padTimer = 0;
    }
  }

  #pollGamepads(): void {
    if (typeof navigator.getGamepads !== "function") {
      return;
    }
    let mask: ButtonMask = 0;
    let connected = 0;
    // OR every connected pad together: two players can both hold buttons, and
    // taking only pads[0] would silently ignore a second controller that the
    // browser reports first.
    for (const pad of navigator.getGamepads()) {
      if (!pad) {
        continue;
      }
      connected += 1;
      for (const [index, bit] of PAD_BITS) {
        if (pad.buttons[index]?.pressed) {
          mask |= bit;
        }
      }
      // Analog sticks drive the D-pad too: most mobile controllers map them
      // to axes rather than to hat buttons.
      const x = pad.axes[0] ?? 0;
      const y = pad.axes[1] ?? 0;
      if (x < -STICK_THRESHOLD) {
        mask |= STICK_LEFT;
      }
      if (x > STICK_THRESHOLD) {
        mask |= STICK_RIGHT;
      }
      if (y < -STICK_THRESHOLD) {
        mask |= STICK_UP;
      }
      if (y > STICK_THRESHOLD) {
        mask |= STICK_DOWN;
      }
    }
    if (connected !== this.#padCount) {
      this.#padCount = connected;
      for (const listener of this.#padListeners) {
        listener(connected);
      }
    }
    if ((mask & ~this.#masks.gamepad) !== 0) {
      this.#emitPhysical();
    }
    if (mask !== this.#masks.gamepad) {
      this.#masks.gamepad = mask;
      this.#emit();
    }
  }

  /** Called by the touch layer when a pointer goes down or up. */
  setTouch(button: Button, pressed: boolean): void {
    this.#set("touch", button, pressed);
  }

  /** Let go of every key at once. */
  #releaseKeyboard(): void {
    if (this.#masks.keyboard !== 0) {
      this.#masks.keyboard = 0;
      this.#emit();
    }
  }

  /** Press or release a button. A release that comes too soon is held back. */
  #set(source: Source, button: Button, pressed: boolean): void {
    const key = `${source}:${button}`;
    window.clearTimeout(this.#lateReleases.get(key));
    this.#lateReleases.delete(key);
    if (pressed) {
      this.#pressedAt.set(key, performance.now());
    } else {
      const early =
        (this.#pressedAt.get(key) ?? 0) + MIN_PRESS_MS - performance.now();
      if (early > 0) {
        this.#lateReleases.set(
          key,
          window.setTimeout(() => {
            this.#lateReleases.delete(key);
            this.#apply(source, button, false);
          }, early),
        );
        return;
      }
    }
    this.#apply(source, button, pressed);
  }

  #apply(source: Source, button: Button, pressed: boolean): void {
    const bit = 1 << button;
    const current = this.#masks[source];
    const next = pressed ? current | bit : current & ~bit;
    if (next === current) {
      return;
    }
    this.#masks[source] = next;
    this.#emit();
  }

  /** The three sources OR'd together: the mask the core sees. */
  #combined(): ButtonMask {
    return this.#masks.keyboard | this.#masks.gamepad | this.#masks.touch;
  }

  #emit(): void {
    const mask = this.#combined();
    for (const listener of this.#listeners) {
      listener(mask);
    }
  }

  /** Subscribe to mask changes. Returns an unsubscribe function. */
  onChange(listener: (mask: ButtonMask) => void): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  /**
   * Subscribe to gamepad connect/disconnect. Delivered with the current count
   * of connected pads so the UI can show whether a controller is live.
   */
  onPadsChange(listener: (pads: number) => void): () => void {
    this.#padListeners.add(listener);
    return () => this.#padListeners.delete(listener);
  }

  /**
   * Subscribe to a press from a physical device: a key, or a gamepad button or
   * stick. Fired on the press, not on the release, and not for repeats.
   */
  onPhysicalInput(listener: () => void): () => void {
    this.#physicalListeners.add(listener);
    return () => this.#physicalListeners.delete(listener);
  }

  #emitPhysical(): void {
    for (const listener of this.#physicalListeners) {
      listener();
    }
  }

  /** Controllers connected right now. */
  get connectedPads(): number {
    return this.#padCount;
  }

  /** Current combined mask, read on demand (e.g. on gamepad attach). */
  get mask(): ButtonMask {
    return this.#combined();
  }
}
