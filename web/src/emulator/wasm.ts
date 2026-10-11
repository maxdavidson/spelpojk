/**
 * The wasm bridge, loaded dynamically so the app can render its "pick a ROM"
 * state while the 80 KB wasm downloads, and so a failed download is a visible
 * error rather than a blank page.
 */
export type WasmModule = typeof import("../wasm/spelpojk_wasm.js");

let cached: WasmModule | null = null;

/**
 * Load and initialise the wasm module. Idempotent: the ESM import is cached by
 * the module registry, so subsequent calls are free.
 *
 * `Vite` rewrites the `?url` suffix into a URL for the `.wasm` asset, which
 * `wasm-bindgen`'s web target fetches relative to the JS module.
 */
export async function loadWasm(): Promise<WasmModule> {
  cached ??= await import("../wasm/spelpojk_wasm.js");
  await cached.default();
  return cached;
}
