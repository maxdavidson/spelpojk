/**
 * A highlight while a finger is on a button, for the controls outside the game:
 * the library, its sheets, and the game's menu buttons. The on-screen pad lights
 * itself (see TouchControls), so it is left out.
 *
 * The highlight follows the finger the way the pad's does, but only one way: it
 * is lit while the finger stays on the element the press began on, and it goes
 * out once the finger slides off or moves far enough to be a drag. It does not
 * come back on the same touch, so a swipe never leaves a button lit.
 */

/** Movement before a press counts as a drag, which clears the highlight. */
const DRAG_SLOP_PX = 10;
const PRESSABLE = "button, [role='button'], label";

/** The element lit now, if any. */
let lit: HTMLElement | null = null;
/** Where the first finger went down, and which finger it was. */
let origin: { x: number; y: number; id: number } | null = null;

function light(el: HTMLElement | null): void {
  lit?.removeAttribute("data-pressed");
  lit = el;
  el?.setAttribute("data-pressed", "true");
}

/** The button under a point, if a press there should light it. */
function pressableAt(x: number, y: number): HTMLElement | null {
  const el = document.elementFromPoint(x, y)?.closest<HTMLElement>(PRESSABLE);
  if (!el || el.closest(".controls") || el.matches(":disabled")) {
    return null;
  }
  return el;
}

/** Light the button under a finger while it is held, for the whole page. */
export function trackPresses(): void {
  window.addEventListener("pointerdown", (event) => {
    // A second finger lights nothing, so the first one's press is not lost.
    if (origin || event.button !== 0) {
      return;
    }
    origin = { x: event.clientX, y: event.clientY, id: event.pointerId };
    light(pressableAt(event.clientX, event.clientY));
  });

  window.addEventListener("pointermove", (event) => {
    if (!lit || !origin || event.pointerId !== origin.id) {
      return;
    }
    const moved = Math.hypot(
      event.clientX - origin.x,
      event.clientY - origin.y,
    );
    if (
      moved > DRAG_SLOP_PX ||
      pressableAt(event.clientX, event.clientY) !== lit
    ) {
      light(null);
    }
  });

  const end = (event: PointerEvent) => {
    if (origin?.id !== event.pointerId) {
      return;
    }
    origin = null;
    light(null);
  };
  window.addEventListener("pointerup", end);
  window.addEventListener("pointercancel", end);
}
