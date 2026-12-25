/**
 * A list row that opens on a tap, and reveals an action on a swipe to the left.
 *
 * The action sits behind the row, so reaching it takes a deliberate drag, not a
 * stray tap. Vertical drags still scroll the list (`touch-action: pan-y`). The
 * row is controlled: `open` says whether the action is showing, and the row
 * reports the change it wants through `onOpenChange`.
 */
import {
  useRef,
  useState,
  type KeyboardEvent,
  type MouseEvent,
  type PointerEvent,
  type ReactNode,
} from "react";

/** How far the row slides to show its action, in pixels. */
const REVEAL_PX = 96;
/** Movement before a press counts as a swipe rather than a tap. */
const DRAG_SLOP_PX = 6;

interface SwipeRowProps {
  open: boolean;
  /** Asked for when a swipe passes halfway, or a tap closes an open row. */
  onOpenChange: (open: boolean) => void;
  /** A tap on a closed row. */
  onTap: () => void;
  /** Delete or Backspace on the row: the way to the action without a swipe. */
  onDeleteKey: () => void;
  /** A button at the row's end, which slides with it but is not part of its tap. */
  aside: ReactNode;
  /** The action behind the row. */
  action: ReactNode;
  children: ReactNode;
  /** Accessible name for the row, which opens on Enter or Space. */
  label: string;
}

export function SwipeRow({
  open,
  onOpenChange,
  onTap,
  onDeleteKey,
  aside,
  action,
  children,
  label,
}: SwipeRowProps) {
  // The offset while a finger is down, or null when the row sits where `open`
  // puts it.
  const [drag, setDrag] = useState<number | null>(null);
  const press = useRef<{ x: number; base: number; id: number } | null>(null);
  // Set by a drag, so the click that may follow it is not taken as a tap, on the
  // row or on the button at its end.
  const moved = useRef(false);

  const rest = open ? -REVEAL_PX : 0;
  const offset = drag ?? rest;

  const onPointerDown = (event: PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0 && event.pointerType === "mouse") {
      return;
    }
    press.current = { x: event.clientX, base: rest, id: event.pointerId };
    moved.current = false;
  };

  const onPointerMove = (event: PointerEvent<HTMLDivElement>) => {
    const current = press.current;
    if (!current || current.id !== event.pointerId) {
      return;
    }
    const dx = event.clientX - current.x;
    if (!moved.current) {
      if (Math.abs(dx) < DRAG_SLOP_PX) {
        return;
      }
      moved.current = true;
      event.currentTarget.setPointerCapture(event.pointerId);
    }
    setDrag(Math.min(0, Math.max(-REVEAL_PX, current.base + dx)));
  };

  const endPress = (event: PointerEvent<HTMLDivElement>) => {
    const current = press.current;
    if (!current || current.id !== event.pointerId) {
      return;
    }
    press.current = null;
    if (drag !== null) {
      onOpenChange(drag < -REVEAL_PX / 2);
    }
    setDrag(null);
  };

  const onClickCapture = (event: MouseEvent<HTMLDivElement>) => {
    if (moved.current) {
      moved.current = false;
      event.stopPropagation();
    }
  };

  const activate = () => {
    if (open) {
      onOpenChange(false);
    } else {
      onTap();
    }
  };

  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key === "Enter" || event.key === " ") {
      // Space would scroll the page as well.
      event.preventDefault();
      activate();
    } else if (event.key === "Delete" || event.key === "Backspace") {
      onDeleteKey();
    }
  };

  return (
    <div className="swipe" data-open={offset < 0}>
      <div className="swipe-action">{action}</div>
      <div
        className="swipe-front"
        data-dragging={drag !== null}
        style={{ transform: `translateX(${offset}px)` }}
        onPointerDown={onPointerDown}
        onPointerMove={onPointerMove}
        onPointerUp={endPress}
        onPointerCancel={endPress}
        onClickCapture={onClickCapture}
      >
        <div
          className="swipe-tap"
          role="button"
          tabIndex={0}
          aria-label={label}
          aria-expanded={open}
          onClick={activate}
          onKeyDown={onKeyDown}
        >
          {children}
        </div>
        {aside}
      </div>
    </div>
  );
}
