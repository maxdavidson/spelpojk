/**
 * The bar's icons, as inline SVG. They take the button's colour through
 * `currentColor`, so they need no icon font or image, and the styling lives in
 * styles.css (`.icon`).
 */

/** Three bars: the menu. */
export function MenuIcon() {
  return (
    <svg
      className="icon"
      viewBox="0 0 24 24"
      aria-hidden="true"
      focusable="false"
    >
      <path d="M4 7h16M4 12h16M4 17h16" />
    </svg>
  );
}

/** A speaker with sound waves when the sound is on, and with a cross when muted. */
export function SpeakerIcon({ muted }: { muted: boolean }) {
  return (
    <svg
      className="icon"
      viewBox="0 0 24 24"
      aria-hidden="true"
      focusable="false"
    >
      <path d="M4 9h3l5-4v14l-5-4H4z" />
      {muted ? (
        <path d="M16 9l6 6m0-6l-6 6" />
      ) : (
        <>
          <path d="M16 9a4 4 0 0 1 0 6" />
          <path d="M18.5 6.5a8 8 0 0 1 0 11" />
        </>
      )}
    </svg>
  );
}
