import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

// Cross-origin isolation makes `SharedArrayBuffer` available on a secure origin
// (localhost, or HTTPS). Hosting has to send these same two headers on every
// response, or the page is not isolated.
const isolation = {
  "Cross-Origin-Opener-Policy": "same-origin",
  "Cross-Origin-Embedder-Policy": "require-corp",
};

export default defineConfig({
  plugins: [react({ compiler: { logDiagnostics: true } })],
  // The wasm crate is a sibling of this package, so a relative base keeps
  // the built assets loadable from a file:// or subpath deployment too.
  base: "./",
  server: { headers: isolation },
  preview: { headers: isolation },
  worker: {
    format: "es",
  },
  build: {
    target: "es2022",
    // Async functions in the wasm glue stay native at this target.
    modulePreload: { polyfill: true },
  },
  optimizeDeps: {
    // The generated wasm crate is plain ESM but not meant to be pre-bundled.
    exclude: ["./src/wasm/spelpojk_wasm.js"],
  },
});
