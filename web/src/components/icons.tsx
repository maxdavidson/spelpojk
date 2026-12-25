/**
 * The icons, as inline SVG. They take the button's color through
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

/** A circle with an "i": about the page. */
export function InfoIcon() {
  return (
    <svg
      className="icon"
      viewBox="0 0 24 24"
      aria-hidden="true"
      focusable="false"
    >
      <circle cx="12" cy="12" r="9" />
      <path d="M12 11v6M12 7.5v.5" />
    </svg>
  );
}

/** A battery: this cartridge keeps its save in battery-backed RAM. */
export function BatteryIcon() {
  return (
    <svg
      className="icon"
      viewBox="0 0 24 24"
      aria-hidden="true"
      focusable="false"
    >
      <rect x="3" y="7" width="16" height="10" rx="2" />
      <path d="M21 10v4M7 10v4M11 10v4" />
    </svg>
  );
}

/** A clock: the cartridge has a real-time clock. */
export function ClockIcon() {
  return (
    <svg
      className="icon"
      viewBox="0 0 24 24"
      aria-hidden="true"
      focusable="false"
    >
      <circle cx="12" cy="12" r="9" />
      <path d="M12 7v5l3 2" />
    </svg>
  );
}

/** A phone with vibration lines: the cartridge has a rumble motor. */
export function VibrateIcon() {
  return (
    <svg
      className="icon"
      viewBox="0 0 24 24"
      aria-hidden="true"
      focusable="false"
    >
      <rect x="7" y="3" width="10" height="18" rx="2" />
      <path d="M3 8v8M21 8v8" />
    </svg>
  );
}

/** Three sliders: the debug view. */
export function DebugIcon() {
  return (
    <svg
      className="icon"
      viewBox="0 0 24 24"
      aria-hidden="true"
      focusable="false"
    >
      <path d="M4 7h10M18 7h2M4 17h2M10 17h10" />
      <circle cx="16" cy="7" r="2" />
      <circle cx="8" cy="17" r="2" />
    </svg>
  );
}

/** A triangle pointing up: the D-pad's arrows, turned in styles.css. */
export function ArrowIcon() {
  return (
    <svg
      className="arrow"
      viewBox="0 0 24 24"
      aria-hidden="true"
      focusable="false"
    >
      <path d="M12 6l8 12H4z" />
    </svg>
  );
}
