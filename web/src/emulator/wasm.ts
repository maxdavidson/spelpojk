/**
 * The wasm bridge, loaded on demand so the app can render its "pick a ROM"
 * state while the wasm downloads.
 *
 * The glue is generated for the bundler target, which imports the `.wasm` as a
 * module and instantiates it while the glue evaluates. So the import is the
 * whole load: the module is evaluated once, concurrent callers share it, and
 * there is nothing to initialise by hand. A failed download is the module
 * map's to keep, so it is reported and needs a reload.
 */
export type WasmModule = typeof import("../wasm/spelpojk_wasm.js");

export function loadWasm(): Promise<WasmModule> {
  return import("../wasm/spelpojk_wasm.js");
}
