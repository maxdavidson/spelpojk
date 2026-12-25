/**
 * Native-feel gestures: no pinch-zoom, and no text selection or context menu.
 *
 * CSS does most of it (`touch-action` in src/styles). The viewport meta tag's
 * `user-scalable=no` is not enough on its own: iOS Safari ignores it, and still
 * pinches. Its gesture events are what it fires for a pinch, so those are
 * cancelled here too, along with a second finger's moves elsewhere on the page.
 */

/** Cancel the browser's own zoom, selection and long-press behaviour. */
export function disableBrowserGestures(): void {
  const cancel = (event: Event) => event.preventDefault();

  // Safari's pinch: `gesturestart`, `gesturechange` and `gestureend` are not in
  // the DOM library's event map, so they are named as strings.
  for (const type of ["gesturestart", "gesturechange", "gestureend"]) {
    document.addEventListener(type, cancel, { passive: false });
  }

  // A pinch on other browsers: a second finger moving on the page.
  document.addEventListener(
    "touchmove",
    (event) => {
      if (event.touches.length > 1) {
        event.preventDefault();
      }
    },
    { passive: false },
  );

  document.addEventListener("contextmenu", cancel);
  document.addEventListener("selectstart", cancel);
}
