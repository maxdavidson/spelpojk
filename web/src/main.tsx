import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { disableBrowserGestures } from "./gestures";
import { trackPresses } from "./press";
import { startUpdates } from "./update";
import "./styles/index.css";

const container = document.getElementById("root");
if (!container) {
  throw new Error("#root is missing from index.html");
}

disableBrowserGestures();
trackPresses();

// Offline support. The service worker is generated at build time only, so dev
// is never cached. It is registered by hand so that an update waits for the
// library: a new version must not reload a game in progress (see update.ts).
if ("serviceWorker" in navigator && import.meta.env.PROD) {
  startUpdates().catch((cause: unknown) => {
    console.warn("no offline support:", cause);
  });
}

createRoot(container).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
