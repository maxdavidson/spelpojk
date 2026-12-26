/**
 * On-off switches. Safari draws a checkbox with the `switch` attribute as the
 * system's own switch, and iOS ticks when it is tapped. Every other browser
 * ignores the attribute, so there the switch is drawn in src/styles/sheets.css.
 */

/** Marks a checkbox as a `switch`. React's types do not know the attribute. */
export function markSwitch(input: HTMLInputElement | null): void {
  input?.setAttribute("switch", "");
}

const NATIVE = "switch" in HTMLInputElement.prototype;

/** One on-off setting. The whole row is the label, so a tap anywhere flips it. */
export function SwitchSetting({
  label,
  on,
  onToggle,
}: {
  label: string;
  on: boolean;
  onToggle: () => void;
}) {
  return (
    <label className="setting">
      <span>{label}</span>
      <input
        ref={markSwitch}
        className={NATIVE ? "setting-switch" : "setting-switch drawn"}
        type="checkbox"
        role="switch"
        checked={on}
        onChange={onToggle}
      />
    </label>
  );
}
