import { useEffect, useRef, useSyncExternalStore } from "react";
import {
  applyUpdate,
  getUpdateStatus,
  lookForUpdate,
  subscribeUpdate,
  type UpdateStatus,
} from "../update";

export function useUpdateStatus(): UpdateStatus {
  return useSyncExternalStore(subscribeUpdate, getUpdateStatus);
}

/** Whether the library shows, and so no game would be lost to a reload. */
const inLibrary = () => document.querySelector(".library") !== null;

/** Update because the player asked. */
export function updateNow(): void {
  applyUpdate(inLibrary);
}

/**
 * Keep the app up to date from the library: look for a new version when the
 * library opens, and when the player comes back to it. One that is ready is
 * swapped in at once if the library has not been touched since it opened, as at
 * launch. After a touch a reload could interrupt something, so it is only offered.
 */
export function useAutoUpdate(allowed: boolean): UpdateStatus {
  const status = useUpdateStatus();
  const touched = useRef(false);

  useEffect(() => {
    const onTouch = () => {
      touched.current = true;
    };
    const onVisible = () => {
      if (document.visibilityState === "visible") {
        lookForUpdate();
      }
    };
    lookForUpdate();
    const events = ["pointerdown", "keydown", "dragenter"] as const;
    for (const type of events) {
      window.addEventListener(type, onTouch, true);
    }
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      for (const type of events) {
        window.removeEventListener(type, onTouch, true);
      }
      document.removeEventListener("visibilitychange", onVisible);
    };
  }, []);

  useEffect(() => {
    if (status === "ready" && allowed && !touched.current) {
      applyUpdate(() => inLibrary() && !touched.current);
    }
  }, [status, allowed]);

  return status;
}
