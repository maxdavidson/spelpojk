/**
 * Button indices, matching the order the wasm bridge documents and the
 * `BUTTONS` array in `wasm/src/lib.rs`. Out-of-range indices are ignored by
 * the core, so nothing here validates against it.
 *
 * Kept as a frozen tuple rather than an enum so the input layer can iterate
 * without a mapping table, and so a bitmask index (`1 << index`) is the
 * canonical representation everywhere.
 */
export const BUTTONS = [
  "Right",
  "Left",
  "Up",
  "Down",
  "A",
  "B",
  "Select",
  "Start",
] as const;

export type Button = (typeof BUTTONS)[number];

/** One bit per button, indexed by the position in {@link BUTTONS}. */
export type ButtonMask = number;

export const enum ButtonBit {
  Right = 1 << 0,
  Left = 1 << 1,
  Up = 1 << 2,
  Down = 1 << 3,
  A = 1 << 4,
  B = 1 << 5,
  Select = 1 << 6,
  Start = 1 << 7,
}
