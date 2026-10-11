import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

export default defineConfig({
  plugins: [react()],
  // The wasm crate is a sibling of this package, so a relative base keeps
  // the built assets loadable from a file:// or subpath deployment too.
  base: "./",
  worker: {
    format: "es",
  },
  build: {
    target: "es2022",
    // wasm-bindgen's glue emits top-level await; keep it.
    modulePreload: { polyfill: true },
  },
  optimizeDeps: {
    // The generated wasm crate is plain ESM but not meant to be pre-bundled.
    exclude: ["./src/wasm/spelpojk_wasm.js"],
  },
});
