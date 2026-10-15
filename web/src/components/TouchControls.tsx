import { useCallback, useRef, useState } from "react";
import { Button } from "../emulator/buttons";

/**
 * One virtual button.
 *
 * Pointer events with capture, not click or touch handlers: each finger gets a
 * stable `pointerId`, so several pads can be held at once, and a finger that
 * slides from one pad to another keeps its press (which is what a diagonal walk
 * needs).
 */
function Pad({
  button,
  label,
  className,
  children,
  onPress,
}: {
  button: Button;
  label: string;
  className?: string;
  children: React.ReactNode;
  onPress: (button: Button, pressed: boolean) => void;
}) {
  // Which pointers hold this pad, so a second finger landing on it does not
  // release the first.
  const holders = useRef(new Set<number>());
  // `data-held` is React state, because a ref change does not re-render.
  const [held, setHeld] = useState(false);

  const down = useCallback(
    (event: React.PointerEvent<HTMLDivElement>) => {
      // Left button only, so a middle click does not open a context menu.
      if (event.button !== 0 && event.pointerType === "mouse") {
        return;
      }
      event.preventDefault();
      const first = holders.current.size === 0;
      holders.current.add(event.pointerId);
      event.currentTarget.setPointerCapture(event.pointerId);
      if (first) {
        setHeld(true);
      }
      onPress(button, true);
    },
    [button, onPress],
  );

  const release = useCallback(
    (event: React.PointerEvent<HTMLDivElement>) => {
      if (!holders.current.delete(event.pointerId)) {
        return;
      }
      if (event.currentTarget.hasPointerCapture(event.pointerId)) {
        event.currentTarget.releasePointerCapture(event.pointerId);
      }
      if (holders.current.size === 0) {
        setHeld(false);
      }
      onPress(button, false);
    },
    [button, onPress],
  );

  // The browser can drop capture on its own (window blur, element removal).
  // Without this the button would stay pressed.
  const lost = useCallback(
    (event: React.PointerEvent<HTMLDivElement>) => {
      if (!holders.current.delete(event.pointerId)) {
        return;
      }
      if (holders.current.size === 0) {
        setHeld(false);
      }
      onPress(button, false);
    },
    [button, onPress],
  );

  return (
    <div
      className={className ? `pad ${className}` : "pad"}
      role="button"
      aria-label={label}
      aria-pressed={held}
      data-held={held}
      onPointerDown={down}
      onPointerUp={release}
      onPointerCancel={lost}
      onLostPointerCapture={lost}
      onContextMenu={(event) => event.preventDefault()}
    >
      {children}
    </div>
  );
}

/**
 * The on-screen controls. They sit in the band around the picture, never over
 * it. The placement is in styles.css.
 */
export function TouchControls({
  onPress,
}: {
  onPress: (button: Button, pressed: boolean) => void;
}) {
  return (
    <div className="controls">
      <Pad
        button={Button.Select}
        label="Select"
        className="select"
        onPress={onPress}
      >
        Select
      </Pad>
      <Pad
        button={Button.Start}
        label="Start"
        className="start"
        onPress={onPress}
      >
        Start
      </Pad>

      <div className="dpad" aria-label="Direction pad">
        <Pad button={Button.Up} label="Up" className="up" onPress={onPress}>
          ▲
        </Pad>
        <Pad
          button={Button.Left}
          label="Left"
          className="left"
          onPress={onPress}
        >
          ◀
        </Pad>
        <Pad
          button={Button.Right}
          label="Right"
          className="right"
          onPress={onPress}
        >
          ▶
        </Pad>
        <Pad
          button={Button.Down}
          label="Down"
          className="down"
          onPress={onPress}
        >
          ▼
        </Pad>
      </div>

      <div className="face" aria-label="Action buttons">
        <Pad button={Button.B} label="B" className="b" onPress={onPress}>
          B
        </Pad>
        <Pad button={Button.A} label="A" className="a" onPress={onPress}>
          A
        </Pad>
      </div>
    </div>
  );
}
