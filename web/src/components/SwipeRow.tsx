/**
 * A list row that opens on a tap, reveals an action on a swipe to the left, and
 * opens a menu on a long press or a right-click.
 *
 * The action sits behind the row, so reaching it takes a deliberate drag, not a
 * stray tap. Vertical drags still scroll the list (`touch-action: pan-y`). The
 * row is controlled: `open` says whether the action is showing, and the row
 * reports the change it wants through `onOpenChange`.
 */
import {
  useEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type MouseEvent,
  type PointerEvent,
  type ReactNode,
} from "react";
import { tick } from "../haptics";

/** How far the row slides to show its action, in pixels. */
const REVEAL_PX = 96;
/** Movement before a press counts as a swipe rather than a tap. */
const DRAG_SLOP_PX = 6;
/** How long a still press takes to open the menu, as on iOS and Android. */
const LONG_PRESS_MS = 500;

interface SwipeRowProps {
  open: boolean;
  /** Asked for when a swipe passes halfway, or a tap closes an open row. */
  onOpenChange: (open: boolean) => void;
  /** A tap on a closed row. */
  onTap: () => void;
  /** Delete or Backspace on the row: the way to the action without a swipe. */
  onDeleteKey: () => void;
  /** A long press, a right-click, or the keyboard's menu key. */
  onMenu: () => void;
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
  onMenu,
  action,
  children,
  label,
}: SwipeRowProps) {
  // The offset while a finger is down, or null when the row sits where `open`
  // puts it.
  const [drag, setDrag] = useState<number | null>(null);
  const press = useRef<{
    x: number;
    y: number;
    base: number;
    id: number;
  } | null>(null);
  // Set by a drag or a long press, so the click that may follow it is not taken
  // as a tap.
  const handled = useRef(false);
  const longPress = useRef(0);
  useEffect(() => () => window.clearTimeout(longPress.current), []);

  const rest = open ? -REVEAL_PX : 0;
  const offset = drag ?? rest;

  const openMenu = () => {
    // The press is spent: moving on does not swipe, and letting go does not play.
    window.clearTimeout(longPress.current);
    press.current = null;
    handled.current = true;
    setDrag(null);
    onMenu();
  };

  const onPointerDown = (event: PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0 && event.pointerType === "mouse") {
      return;
    }
    press.current = {
      x: event.clientX,
      y: event.clientY,
      base: rest,
      id: event.pointerId,
    };
    handled.current = false;
    window.clearTimeout(longPress.current);
    longPress.current = window.setTimeout(() => {
      tick();
      openMenu();
    }, LONG_PRESS_MS);
  };

  const onPointerMove = (event: PointerEvent<HTMLDivElement>) => {
    const current = press.current;
    if (!current || current.id !== event.pointerId) {
      return;
    }
    const dx = event.clientX - current.x;
    if (Math.hypot(dx, event.clientY - current.y) >= DRAG_SLOP_PX) {
      window.clearTimeout(longPress.current);
    }
    if (!handled.current) {
      if (Math.abs(dx) < DRAG_SLOP_PX) {
        return;
      }
      handled.current = true;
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
    window.clearTimeout(longPress.current);
    if (drag !== null) {
      onOpenChange(drag < -REVEAL_PX / 2);
    }
    setDrag(null);
  };

  const onClick = () => {
    if (handled.current) {
      handled.current = false;
      return;
    }
    activate();
  };

  // A right-click, and on Android a long press too, a little before or after ours.
  const onContextMenu = (event: MouseEvent<HTMLDivElement>) => {
    event.preventDefault();
    openMenu();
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
    } else if (
      event.key === "ContextMenu" ||
      (event.key === "F10" && event.shiftKey)
    ) {
      event.preventDefault();
      onMenu();
    }
  };

  return (
    <div className="swipe" data-open={offset < 0}>
      <div className="swipe-action">{action}</div>
      <div
        className="swipe-front"
        role="button"
        tabIndex={0}
        aria-label={label}
        aria-expanded={open}
        aria-keyshortcuts="Shift+F10 Delete"
        data-dragging={drag !== null}
        style={{ transform: `translateX(${offset}px)` }}
        onPointerDown={onPointerDown}
        onPointerMove={onPointerMove}
        onPointerUp={endPress}
        onPointerCancel={endPress}
        onClick={onClick}
        onContextMenu={onContextMenu}
        onKeyDown={onKeyDown}
      >
        {children}
      </div>
    </div>
  );
}
