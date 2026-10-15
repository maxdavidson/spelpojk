/**
 * Button indices, matching the order the wasm bridge documents and the
 * `BUTTONS` array in `wasm/src/lib.rs`. Out-of-range indices are ignored by
 * the core, so nothing here validates against it.
 *
 * A readonly tuple rather than an enum, so the input layer can iterate it
 * without a mapping table, and a bitmask index (`1 << index`) is the canonical
 * representation everywhere.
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
