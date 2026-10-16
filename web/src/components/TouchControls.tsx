import { useCallback, useEffect, useRef, useState } from "react";
import { Button } from "../emulator/buttons";
import { tick } from "../haptics";

/** Marks a checkbox as a `switch`, the control iOS gives haptic feedback for. */
function markSwitch(input: HTMLInputElement | null): void {
  input?.setAttribute("switch", "");
}

/**
 * One virtual button: the visible pad, with a switch over it.
 *
 * iOS ticks for a real tap on a `switch` checkbox (see haptics.ts), so the
 * checkbox covers the pad and takes the tap. It is never seen, focused or read.
 * Presses are tracked per pointer in TouchControls, not by the pad itself.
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
 * The on-screen controls. They sit in the band around the picture, never over
 * it. The placement is in styles.css.
 *
 * Presses are tracked per pointer, with no pointer capture: capture would move
 * the tap's click off the switch, and the switch is what makes the tick. A
 * finger keeps the button it went down on, even if it slides onto another pad,
 * which is what a diagonal walk needs.
 */
export function TouchControls({
  onPress,
}: {
  onPress: (button: Button, pressed: boolean) => void;
}) {
  // The button each pointer holds, until that pointer lifts.
  const pointers = useRef(new Map<number, Button>());
  // How many pointers hold each button, so a second finger on a pad does not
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

  const onPointerDown = useCallback(
    (event: React.PointerEvent<HTMLDivElement>) => {
      // Left button only, so a middle click does not press a pad.
      if (event.button !== 0 && event.pointerType === "mouse") {
        return;
      }
      const target = event.target;
      if (!(target instanceof Element)) {
        return;
      }
      const pad = target.closest<HTMLElement>("[data-button]");
      if (!pad || pointers.current.has(event.pointerId)) {
        return;
      }
      const button = Number(pad.dataset.button) as Button;
      pointers.current.set(event.pointerId, button);
      press(button);
    },
    [press],
  );

  // A finger can lift anywhere, including off the controls, so the lift is
  // listened for on the window.
  useEffect(() => {
    const lift = (event: PointerEvent) => {
      const button = pointers.current.get(event.pointerId);
      if (button === undefined) {
        return;
      }
      pointers.current.delete(event.pointerId);
      release(button);
    };
    window.addEventListener("pointerup", lift);
    window.addEventListener("pointercancel", lift);
    return () => {
      window.removeEventListener("pointerup", lift);
      window.removeEventListener("pointercancel", lift);
    };
  }, [release]);

  // Unmounting (the game is left) releases whatever is still held.
  useEffect(
    () => () => {
      for (const button of holders.current.keys()) {
        onPress(button, false);
      }
      holders.current.clear();
      pointers.current.clear();
    },
    [onPress],
  );

  const isHeld = (button: Button) => (heldMask & (1 << button)) !== 0;

  return (
    <div className="controls" onPointerDown={onPointerDown}>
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

      <div className="dpad" aria-label="Direction pad">
        <Pad
          button={Button.Up}
          label="Up"
          className="up"
          held={isHeld(Button.Up)}
        >
          ▲
        </Pad>
        <Pad
          button={Button.Left}
          label="Left"
          className="left"
          held={isHeld(Button.Left)}
        >
          ◀
        </Pad>
        <Pad
          button={Button.Right}
          label="Right"
          className="right"
          held={isHeld(Button.Right)}
        >
          ▶
        </Pad>
        <Pad
          button={Button.Down}
          label="Down"
          className="down"
          held={isHeld(Button.Down)}
        >
          ▼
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
