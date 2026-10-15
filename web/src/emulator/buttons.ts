/**
 * The buttons, as the wasm bridge's `Button` enum (`wasm/src/lib.rs`). A
 * button's mask bit is `1 << button`, so a `ButtonMask` means the same to the
 * input layer, the worker and the core. The enum is the only list of buttons;
 * nothing here restates its values.
 */
import { Button } from "spelpojk-wasm";

export { Button };

/** One bit per button: bit `button` is set while it is held. */
export type ButtonMask = number;
