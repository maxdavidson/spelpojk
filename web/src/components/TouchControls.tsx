import { useCallback, useEffect, useRef, useState } from "react";
import { Button } from "../emulator/buttons";
import type { InputManager } from "../emulator/input";
import { tick } from "../haptics";
import { ArrowIcon } from "./icons";

/**
 * The D-pad's dead zone: within this distance of its centre, as a share of its
 * half-size, a finger presses nothing. Small, so a finger sliding across the
 * middle switches from one side to the other without a pause.
 */
const DPAD_DEADZONE = 0.12;
/**
 * The angle, as a ratio, that separates one direction from two. Closer to an
 * axis than 30 degrees is that direction alone; between 30 and 60 degrees is a
 * diagonal, both directions at once.
 */
const DPAD_DIAGONAL = Math.tan(Math.PI / 6);

/** Marks a checkbox as a `switch`, the control iOS gives haptic feedback for. */
function markSwitch(input: HTMLInputElement | null): void {
  input?.setAttribute("switch", "");
}

/**
 * One virtual button: the visible pad, with a switch over it.
 *
 * iOS ticks for a real tap on a `switch` checkbox (see haptics.ts), so the
 * checkbox covers the pad and takes the tap. It is never seen, focused or read.
 * Which pad a finger is on is worked out from the finger's position, in
 * TouchControls, not from the element the touch started on.
 */
function Pad({
  button,
  label,
  className,
  held,
  children,
}: {
  button: Button;
  label: string;
  className?: string;
  held: boolean;
  children: React.ReactNode;
}) {
  return (
    <div
      className={className ? `pad ${className}` : "pad"}
      role="button"
      aria-label={label}
      aria-pressed={held}
      data-button={button}
      data-held={held}
      onContextMenu={(event) => event.preventDefault()}
    >
      {children}
      <input
        ref={markSwitch}
        className="switch"
        type="checkbox"
        tabIndex={-1}
        aria-hidden="true"
      />
    </div>
  );
}

/**
 * The buttons under a point. The D-pad reads a direction from where the point
 * is inside it, so a point between two arms is two directions. Any other pad is
 * the one under the point, if there is one.
 */
function buttonsAt(
  x: number,
  y: number,
  controls: HTMLElement,
  dpad: HTMLElement,
): Set<Button> {
  const found = new Set<Button>();
  const box = dpad.getBoundingClientRect();
  if (x >= box.left && x <= box.right && y >= box.top && y <= box.bottom) {
    const hx = (x - (box.left + box.width / 2)) / (box.width / 2);
    const hy = (y - (box.top + box.height / 2)) / (box.height / 2);
    if (Math.hypot(hx, hy) < DPAD_DEADZONE) {
      return found;
    }
    const ax = Math.abs(hx);
    const ay = Math.abs(hy);
    const horizontal = ay <= ax * DPAD_DIAGONAL;
    const vertical = ax <= ay * DPAD_DIAGONAL;
    if (horizontal) {
      found.add(hx < 0 ? Button.Left : Button.Right);
    } else if (vertical) {
      found.add(hy < 0 ? Button.Up : Button.Down);
    } else {
      found.add(hx < 0 ? Button.Left : Button.Right);
      found.add(hy < 0 ? Button.Up : Button.Down);
    }
    return found;
  }
  const pad = document
    .elementFromPoint(x, y)
    ?.closest<HTMLElement>("[data-button]");
  if (pad && controls.contains(pad)) {
    found.add(Number(pad.dataset.button) as Button);
  }
  return found;
}

/** How long the controls stay solid after the last touch, in milliseconds. */
const FADE_AFTER_MS = 6000;

/**
 * Whether the on-screen controls show, and whether they have faded. They hide
 * while a keyboard or a gamepad is in use, and while a gamepad is connected at
 * all. A touch on the screen shows them again, so a keyboard on an iPad still
 * leaves the pad to a finger. With no touch for a while they fade, and a finger
 * held down keeps them up.
 */
function useControlsVisible(input: InputManager): {
  visible: boolean;
  faded: boolean;
} {
  const [visible, setVisible] = useState(() => input.connectedPads === 0);
  const [faded, setFaded] = useState(false);
  useEffect(() => {
    // Listened for on the window: hidden controls take no pointer events.
    let touching = 0;
    let timer = 0;
    const armFade = () => {
      window.clearTimeout(timer);
      timer = window.setTimeout(() => setFaded(true), FADE_AFTER_MS);
    };
    const onDown = (event: PointerEvent) => {
      if (event.pointerType !== "touch") {
        return;
      }
      touching += 1;
      window.clearTimeout(timer);
      setFaded(false);
      setVisible(true);
    };
    const onUp = (event: PointerEvent) => {
      if (event.pointerType !== "touch") {
        return;
      }
      touching = Math.max(0, touching - 1);
      if (touching === 0) {
        armFade();
      }
    };
    armFade();
    window.addEventListener("pointerdown", onDown);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onUp);
    const stopPhysical = input.onPhysicalInput(() => setVisible(false));
    const stopPads = input.onPadsChange((pads) => setVisible(pads === 0));
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener("pointerdown", onDown);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onUp);
      stopPhysical();
      stopPads();
    };
  }, [input]);
  return { visible, faded };
}

/**
 * The on-screen controls, translucent and over the corners of the picture. The
 * placement and the look are in styles.css.
 *
 * A finger holds whatever is under it. Sliding onto a button presses it, and
 * sliding off releases it, as on a physical pad. The D-pad takes its direction
 * from the finger's place within it, so diagonals are two directions at once.
 * Presses are followed by position, not by the element a touch began on, so a
 * finger can slide onto any button. Fingers that start on the picture press
 * nothing.
 */
export function TouchControls({
  onPress,
  input,
}: {
  onPress: (button: Button, pressed: boolean) => void;
  input: InputManager;
}) {
  const { visible, faded } = useControlsVisible(input);
  const controlsRef = useRef<HTMLDivElement>(null);
  const dpadRef = useRef<HTMLDivElement>(null);
  // The buttons each finger holds right now, by pointer.
  const fingers = useRef(new Map<number, Set<Button>>());
  // How many fingers hold each button, so a second finger on a pad does not
  // release the first.
  const holders = useRef(new Map<Button, number>());
  // The buttons held, one bit each (`1 << button`), for the pads' `held` state.
  const [heldMask, setHeldMask] = useState(0);

  const press = useCallback(
    (button: Button) => {
      const count = holders.current.get(button) ?? 0;
      holders.current.set(button, count + 1);
      if (count === 0) {
        tick();
        setHeldMask((mask) => mask | (1 << button));
        onPress(button, true);
      }
    },
    [onPress],
  );

  const release = useCallback(
    (button: Button) => {
      const count = holders.current.get(button) ?? 0;
      if (count > 1) {
        holders.current.set(button, count - 1);
        return;
      }
      holders.current.delete(button);
      setHeldMask((mask) => mask & ~(1 << button));
      onPress(button, false);
    },
    [onPress],
  );

  /** Make a finger hold exactly the buttons under it at this point. */
  const follow = useCallback(
    (finger: number, x: number, y: number) => {
      const controls = controlsRef.current;
      const dpad = dpadRef.current;
      const held = fingers.current.get(finger);
      if (!controls || !dpad || !held) {
        return;
      }
      const next = buttonsAt(x, y, controls, dpad);
      for (const button of next) {
        if (!held.has(button)) {
          press(button);
        }
      }
      for (const button of held) {
        if (!next.has(button)) {
          release(button);
        }
      }
      fingers.current.set(finger, next);
    },
    [press, release],
  );

  const onPointerDown = useCallback(
    (event: React.PointerEvent<HTMLDivElement>) => {
      // Left button only, so a middle click does not press a pad.
      if (event.button !== 0 && event.pointerType === "mouse") {
        return;
      }
      if (fingers.current.has(event.pointerId)) {
        return;
      }
      fingers.current.set(event.pointerId, new Set());
      follow(event.pointerId, event.clientX, event.clientY);
    },
    [follow],
  );

  // A finger moves and lifts anywhere, including off the controls, so both are
  // listened for on the window.
  useEffect(() => {
    const move = (event: PointerEvent) => {
      follow(event.pointerId, event.clientX, event.clientY);
    };
    const lift = (event: PointerEvent) => {
      const held = fingers.current.get(event.pointerId);
      if (!held) {
        return;
      }
      fingers.current.delete(event.pointerId);
      for (const button of held) {
        release(button);
      }
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", lift);
    window.addEventListener("pointercancel", lift);
    return () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", lift);
      window.removeEventListener("pointercancel", lift);
    };
  }, [follow, release]);

  // Unmounting (the game is left) releases whatever is still held.
  useEffect(
    () => () => {
      for (const button of holders.current.keys()) {
        onPress(button, false);
      }
      holders.current.clear();
      fingers.current.clear();
    },
    [onPress],
  );

  // Hiding the controls lets go of whatever they still hold.
  useEffect(() => {
    if (visible) {
      return;
    }
    fingers.current.clear();
    for (const button of holders.current.keys()) {
      onPress(button, false);
    }
    holders.current.clear();
    setHeldMask(0);
  }, [visible, onPress]);

  const isHeld = (button: Button) => (heldMask & (1 << button)) !== 0;

  return (
    <div
      className="controls"
      ref={controlsRef}
      hidden={!visible}
      data-faded={faded}
      onPointerDown={onPointerDown}
    >
      <div className="system">
        <Pad
          button={Button.Select}
          label="Select"
          className="select"
          held={isHeld(Button.Select)}
        >
          Select
        </Pad>
        <Pad
          button={Button.Start}
          label="Start"
          className="start"
          held={isHeld(Button.Start)}
        >
          Start
        </Pad>
      </div>

      <div className="dpad" ref={dpadRef} aria-label="Direction pad">
        <Pad
          button={Button.Up}
          label="Up"
          className="up"
          held={isHeld(Button.Up)}
        >
          <ArrowIcon />
        </Pad>
        <Pad
          button={Button.Left}
          label="Left"
          className="left"
          held={isHeld(Button.Left)}
        >
          <ArrowIcon />
        </Pad>
        <Pad
          button={Button.Right}
          label="Right"
          className="right"
          held={isHeld(Button.Right)}
        >
          <ArrowIcon />
        </Pad>
        <Pad
          button={Button.Down}
          label="Down"
          className="down"
          held={isHeld(Button.Down)}
        >
          <ArrowIcon />
        </Pad>
      </div>

      <div className="face" aria-label="Action buttons">
        <Pad button={Button.B} label="B" className="b" held={isHeld(Button.B)}>
          B
        </Pad>
        <Pad button={Button.A} label="A" className="a" held={isHeld(Button.A)}>
          A
        </Pad>
      </div>
    </div>
  );
}
