/**
 * Fullscreen control.
 *
 * A mobile player wants the picture to use the whole screen, and the Fullscreen
 * API is the only way to get it — hiding the URL bar needs the page to have been
 * launched from the home screen, which nobody does.
 *
 * The API is a mess of prefixes and optional methods, which is why this wraps
 * it rather than calling `element.requestFullscreen()` directly: Safari has its
 * own spelling on `Element` (`webkitRequestFullscreen`) and on `Document`
 * (`webkitFullscreenElement`), and `exitFullscreen` is missing on the
 * document in some versions. Guarding each one keeps a browser that supports
 * none of them from throwing on mount.
 *
 * The one platform where this does not work is the iPhone: iOS Safari does not
 * implement the Fullscreen API for elements at all (only video, and only
 * video that is playing). An iPad works. That is a platform limitation, not a
 * gap here — hence the explicit "fullscreen is unavailable" state the UI can
 * read, so it can say so instead of offering a button that does nothing.
 */

import { useCallback, useEffect, useState } from "react";

/** The element fullscreen is entered on. The app root, so the chrome hides too. */
const FULLSCREEN_TARGET_SELECTOR = ".app";

/** Fullscreen API surface a browser may offer, in its most permissive spelling. */
interface FullscreenDocument extends Omit<
  Document,
  "fullscreenElement" | "exitFullscreen"
> {
  webkitFullscreenElement?: Element | null;
  webkitExitFullscreen?: () => Promise<void> | void;
  fullscreenElement?: Element | null;
  exitFullscreen?: () => Promise<void> | void;
}

interface FullscreenElement extends Omit<HTMLElement, "requestFullscreen"> {
  webkitRequestFullscreen?: () => Promise<void> | void;
  requestFullscreen?: () => Promise<void> | void;
}

/** Does this browser expose *any* spelling of the enter-fullscreen call? */
function fullscreenSupported(): boolean {
  const probe = document.createElement("div") as FullscreenElement;
  return Boolean(probe.requestFullscreen ?? probe.webkitRequestFullscreen);
}

function fullscreenTarget(): FullscreenElement | null {
  return document.querySelector<HTMLElement>(
    FULLSCREEN_TARGET_SELECTOR,
  ) as FullscreenElement | null;
}

/** Which element is currently fullscreen, per whichever spelling is live. */
function currentFullscreenElement(): Element | null {
  const doc = document as FullscreenDocument;
  return doc.fullscreenElement ?? doc.webkitFullscreenElement ?? null;
}

function requestFullscreen(): void {
  const target = fullscreenTarget();
  if (!target) {
    return;
  }
  const enter = target.requestFullscreen ?? target.webkitRequestFullscreen;
  if (!enter) {
    return;
  }
  // Both spellings return a promise that rejects if the call is not allowed
  // (no user gesture, or an element that cannot go fullscreen). Swallowed
  // deliberately: the button simply does nothing, which is what a user who
  // pressed it mid-interaction would expect anyway.
  void Promise.resolve(enter.call(target)).catch(() => {});
}

function exitFullscreen(): void {
  const doc = document as FullscreenDocument;
  const leave = doc.exitFullscreen ?? doc.webkitExitFullscreen;
  if (!leave) {
    return;
  }
  void Promise.resolve(leave.call(doc)).catch(() => {});
}

export type FullscreenState = "off" | "on" | "unsupported";

/**
 * Track whether fullscreen is active, and expose a toggle.
 *
 * The state is read from the document on every `fullscreenchange` (and its
 * webkit-prefixed sibling) rather than tracked locally, because fullscreen can
 * also be left by pressing Escape or the browser's own gesture — a local flag
 * would then be wrong and the button would offer "exit" while already out.
 */
export function useFullscreen(): {
  state: FullscreenState;
  supported: boolean;
  toggle: () => void;
} {
  const [supported] = useState(fullscreenSupported);
  const [active, setActive] = useState(
    () => currentFullscreenElement() !== null,
  );

  useEffect(() => {
    if (!supported) {
      return undefined;
    }

    const sync = () => setActive(currentFullscreenElement() !== null);
    // Both spellings, because Safari only fires the prefixed one.
    document.addEventListener("fullscreenchange", sync);
    document.addEventListener("webkitfullscreenchange", sync);
    return () => {
      document.removeEventListener("fullscreenchange", sync);
      document.removeEventListener("webkitfullscreenchange", sync);
    };
  }, [supported]);

  const toggle = useCallback(() => {
    if (!supported) {
      return;
    }
    if (currentFullscreenElement()) {
      exitFullscreen();
    } else {
      requestFullscreen();
    }
  }, [supported]);

  return {
    state: supported ? (active ? "on" : "off") : "unsupported",
    supported,
    toggle,
  };
}
