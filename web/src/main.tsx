import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { disableBrowserGestures } from "./gestures";
import { trackPresses } from "./press";
import "./styles/index.css";

const container = document.getElementById("root");
if (!container) {
  throw new Error("#root is missing from index.html");
}

disableBrowserGestures();
trackPresses();

// Offline support. The service worker is generated at build time only, so dev
// is never cached. It is registered by hand so that an update waits until the
// open page is closed: a new version must not reload a game in progress.
if ("serviceWorker" in navigator && import.meta.env.PROD) {
  void navigator.serviceWorker.register("./sw.js");
}

createRoot(container).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
