import { useEffect } from "react";
import type { GameSession } from "./GameSession";

/**
 * V cycles the speed, B the frame blend and G the pixel grid. The speed shows only
 * while the game runs, so V waits for that; the blend and the grid are in the
 * pause menu too, so B and G work there as well. Matched on `key`, so it is the
 * letter printed on the keyboard in use. Modified keys (Cmd+V paste) and typing in
 * a field are left alone.
 */
export function useShortcuts(session: GameSession): void {
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      const { target } = event;
      const typing =
        target instanceof HTMLElement &&
        (target.isContentEditable ||
          target.matches("input:not([type=checkbox]), select, textarea"));
      if (
        typing ||
        event.repeat ||
        event.ctrlKey ||
        event.metaKey ||
        event.altKey
      ) {
        return;
      }
      const { phase } = session.getState();
      const key = event.key?.toLowerCase();
      if (key === "v" && phase === "running") {
        session.cycleSpeed();
      } else if (key === "b" && phase !== "library") {
        session.cycleBlend();
      } else if (key === "g" && phase !== "library") {
        session.toggleGrid();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [session]);
}
