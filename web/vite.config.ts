// @ts-expect-error: the project does not install the types of Node.
import { execFileSync } from "node:child_process";
import basicSsl from "@vitejs/plugin-basic-ssl";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";
import { VitePWA } from "vite-plugin-pwa";

// Cross-origin isolation makes `SharedArrayBuffer` available on a secure origin
// (localhost, or HTTPS). Hosting has to send these same two headers on every
// response, or the page is not isolated.
const isolation = {
  "Cross-Origin-Opener-Policy": "same-origin",
  "Cross-Origin-Embedder-Policy": "require-corp",
};

/** The commit the build is made from, with its date, for the About sheet. */
function version(): string {
  try {
    return execFileSync("git", ["log", "-1", "--format=%h, %cs"], {
      encoding: "utf8",
    }).trim();
  } catch {
    return "unknown";
  }
}

export default defineConfig(({ mode }) => ({
  plugins: [
    react({ compiler: { logDiagnostics: true } }),
    // Offline support: the service worker precaches the build (the app shell,
    // the emulator worker, the wasm core, the icons). The manifest is the
    // static public/manifest.json, and the worker is registered in main.tsx.
    VitePWA({
      manifest: false,
      injectRegister: false,
      workbox: {
        globPatterns: ["**/*.{js,css,html,svg,png,json,wasm}"],
        navigateFallback: "index.html",
      },
      devOptions: { enabled: false },
    }),
    // `npm run dev:https` (mode `https`) serves a self-signed certificate, so a
    // phone on the LAN gets a secure context, and with it SharedArrayBuffer.
    ...(mode === "https" ? [basicSsl()] : []),
    // `server.headers` is not sent on a 304, and Safari then refuses the
    // revalidated modules of the worker, so a reload stops the emulator. Set
    // ahead of Vite's own middleware, the headers go out on every response.
    {
      name: "isolation-on-every-response",
      configureServer(server) {
        server.middlewares.use((_req, res, next) => {
          for (const [name, value] of Object.entries(isolation)) {
            res.setHeader(name, value);
          }
          next();
        });
      },
    },
  ],
  define: { __VERSION__: JSON.stringify(version()) },
  // A relative base keeps the built assets loadable from a file:// or subpath
  // deployment too.
  base: "./",
  server: { headers: isolation },
  preview: { headers: isolation },
  worker: {
    format: "es",
  },
  build: {
    // Async functions in the wasm glue stay native at this target.
    modulePreload: { polyfill: true },
  },
  optimizeDeps: {
    // The generated wasm glue is plain ESM but not meant to be pre-bundled.
    exclude: ["spelpojk-wasm"],
  },
}));
