import basicSsl from "@vitejs/plugin-basic-ssl";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

// Cross-origin isolation makes `SharedArrayBuffer` available on a secure origin
// (localhost, or HTTPS). Hosting has to send these same two headers on every
// response, or the page is not isolated.
const isolation = {
  "Cross-Origin-Opener-Policy": "same-origin",
  "Cross-Origin-Embedder-Policy": "require-corp",
};

export default defineConfig(({ mode }) => ({
  plugins: [
    react({ compiler: { logDiagnostics: true } }),
    // `npm run dev:https` (mode `https`) serves a self-signed certificate, so a
    // phone on the LAN gets a secure context, and with it SharedArrayBuffer.
    ...(mode === "https" ? [basicSsl()] : []),
  ],
  // A relative base keeps the built assets loadable from a file:// or subpath
  // deployment too.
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
    // The generated wasm glue is plain ESM but not meant to be pre-bundled.
    exclude: ["spelpojk-wasm"],
  },
}));
