import { useCallback, useRef, useState } from "react";
import type { Button } from "../emulator/buttons";

/**
 * One virtual button.
 *
 * Multi-touch is the requirement, and it is why this uses pointer events with
 * `setPointerCapture` rather than click handlers or `touchstart`/`touchend`:
 *
 *  - `click` fires once per tap and gives no notion of *held*, so a D-pad press
 *    could not accelerate the player.
 *  - Raw `touchstart`/`touchmove`/`touchend` need a `touch.identifier` ->
 *    button map, and browsers cancel the touch stream on a scroll gesture.
 *  - Pointer events give a stable `pointerId` per finger, and capture keeps
 *    the events for that finger flowing to the element even after the finger
 *    slides off it — which is what makes a diagonal walk possible.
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
  className: string;
  children: React.ReactNode;
  onPress: (button: Button, pressed: boolean) => void;
}) {
  // Which pointers currently hold this pad: a second finger landing on the
  // same pad must not release the first one.
  const holders = useRef(new Set<number>());
  // A ref mutation does not re-render, so `data-held` (the visual *and* the
  // accessible state both) has to come from React state fed by the same
  // events. Without it the pad looks unpressed while it is being held.
  const [held, setHeld] = useState(false);

  const down = useCallback(
    (event: React.PointerEvent<HTMLDivElement>) => {
      // Left button only: a trackpad middle-click would otherwise open a
      // context menu on some platforms.
      if (event.button !== 0 && event.pointerType === "mouse") return;
      event.preventDefault();
      const first = holders.current.size === 0;
      holders.current.add(event.pointerId);
      // Capture keeps the up event on this element even if the finger slides
      // away before lifting.
      event.currentTarget.setPointerCapture(event.pointerId);
      if (first) setHeld(true);
      onPress(button, true);
    },
    [button, onPress],
  );

  const release = useCallback(
    (event: React.PointerEvent<HTMLDivElement>) => {
      if (!holders.current.delete(event.pointerId)) return;
      if (event.currentTarget.hasPointerCapture(event.pointerId)) {
        event.currentTarget.releasePointerCapture(event.pointerId);
      }
      // The pad reads as released only once the last finger leaves it.
      if (holders.current.size === 0) setHeld(false);
      onPress(button, false);
    },
    [button, onPress],
  );

  // `lostpointercapture` is the safety net: it fires if the browser drops the
  // capture for a reason of its own (window blur, element removal), which
  // would otherwise leave the button pressed forever.
  const lost = useCallback(
    (event: React.PointerEvent<HTMLDivElement>) => {
      if (!holders.current.delete(event.pointerId)) return;
      if (holders.current.size === 0) setHeld(false);
      onPress(button, false);
    },
    [button, onPress],
  );

  return (
    <div
      className={className}
      role="button"
      aria-label={label}
      aria-pressed={held}
      data-held={held}
      data-button={button}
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
 * On-screen controls, floating over the bottom of the stage.
 *
 * The order is deliberate and follows how the hands actually land on a phone:
 * the D-pad and the A/B cluster are the two things a thumb rests on, so they go
 * to the outer edges where the thumbs are; Select and Start are pressed only
 * occasionally, so they sit between them toward the centre, out of the way of
 * the hands that are holding the other two.
 */
export function TouchControls({
  onPress,
  visible = true,
}: {
  onPress: (button: Button, pressed: boolean) => void;
  visible?: boolean;
}) {
  if (!visible) return null;

  return (
    <div className="controls">
      {/* Select and Start. Above the thumb clusters in portrait, so the D-pad
          and A/B keep the bottom baseline the thumbs rest on; taken out of the
          flow in landscape to sit centred between them. The group is centred
          by the parent's `align-items: center`, not by flex spacing, so it
          lands on the stage's centre line exactly. */}
      <div className="sys" aria-label="System buttons">
        <Pad
          button="Select"
          label="Select"
          className="sys-btn"
          onPress={onPress}
        >
          Select
        </Pad>
        <Pad
          button="Start"
          label="Start"
          className="sys-btn"
          onPress={onPress}
        >
          Start
        </Pad>
      </div>

      {/* The two thumb clusters, sharing one baseline at the outer edges. */}
      <div className="crow">
        <div className="dpad" aria-label="Direction pad">
          <Pad button="Up" label="Up" className="cell up" onPress={onPress}>
            ▲
          </Pad>
          <Pad button="Left" label="Left" className="cell left" onPress={onPress}>
            ◀
          </Pad>
          <Pad
            button="Right"
            label="Right"
            className="cell right"
            onPress={onPress}
          >
            ▶
          </Pad>
          <Pad button="Down" label="Down" className="cell down" onPress={onPress}>
            ▼
          </Pad>
        </div>

        <div className="face" aria-label="Action buttons">
          <Pad button="B" label="B" className="btn" onPress={onPress}>
            B
          </Pad>
          <Pad button="A" label="A" className="btn" onPress={onPress}>
            A
          </Pad>
        </div>
      </div>
    </div>
  );
}
