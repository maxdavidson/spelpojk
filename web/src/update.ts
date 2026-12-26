/**
 * Updates of the installed app. The service worker downloads a new version in the
 * background and then waits, since swapping it in needs a reload, and a reload must
 * not end a game. The library is where it is safe: see useUpdate.
 *
 * There is no service worker in dev or on an insecure origin, and the status then
 * stays "off".
 */

export type UpdateStatus =
  | "off"
  | "idle"
  /** The page has just reloaded into a new version. */
  | "updated"
  /** Asked for by hand, and what came of it. */
  | "checking"
  | "current"
  | "failed"
  | "downloading"
  /** A new version is here, and a reload would show it. */
  | "ready"
  /** Being swapped in, with a reload to follow. */
  | "updating";

/** How long the page says it was updated. */
const UPDATED_NOTE_MS = 6000;
/** Set over the reload, so the new version can say it is new. */
const UPDATED_KEY = "spelpojk.updated";

let status: UpdateStatus = "off";
let registration: ServiceWorkerRegistration | null = null;
const listeners = new Set<() => void>();

function set(next: UpdateStatus): void {
  if (next !== status) {
    status = next;
    for (const listener of listeners) {
      listener();
    }
  }
}

export const getUpdateStatus = (): UpdateStatus => status;

export function subscribeUpdate(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** Take and clear the mark left by the reload. Storage may be refused. */
function takeUpdatedMark(): boolean {
  try {
    const marked = sessionStorage.getItem(UPDATED_KEY) !== null;
    sessionStorage.removeItem(UPDATED_KEY);
    return marked;
  } catch {
    return false;
  }
}

/** Follow a worker as it installs. The very first one is not an update. */
function followInstall(found: ServiceWorkerRegistration): void {
  const worker = found.installing;
  if (!worker || !found.active) {
    return;
  }
  set("downloading");
  const onChange = () => {
    if (worker.state === "installing") {
      return;
    }
    worker.removeEventListener("statechange", onChange);
    set(worker.state === "redundant" ? "failed" : "ready");
  };
  worker.addEventListener("statechange", onChange);
}

/** Register the service worker, and watch for new versions of it. */
export async function startUpdates(): Promise<void> {
  const found = await navigator.serviceWorker.register("./sw.js");
  registration = found;
  if (takeUpdatedMark()) {
    set("updated");
    window.setTimeout(() => {
      if (status === "updated") {
        set("idle");
      }
    }, UPDATED_NOTE_MS);
  } else {
    set("idle");
  }
  found.addEventListener("updatefound", () => followInstall(found));
  // Another tab swapped the new version in, so this one is behind.
  navigator.serviceWorker.addEventListener("controllerchange", () => {
    if (status !== "updating") {
      set("ready");
    }
  });
  if (found.waiting && found.active) {
    set("ready");
  } else {
    followInstall(found);
  }
}

/** Look for a new version, saying nothing unless there is one. */
export function lookForUpdate(): void {
  // Offline, most likely. The next look may do better.
  registration?.update().catch(() => undefined);
}

/** Look for a new version because the player asked, and say what came of it. */
export async function checkForUpdate(): Promise<void> {
  if (
    !registration ||
    status === "downloading" ||
    status === "ready" ||
    status === "updating"
  ) {
    return;
  }
  set("checking");
  try {
    await registration.update();
    // Read again: an update found meanwhile has moved the status on.
    if (getUpdateStatus() === "checking") {
      set("current");
    }
  } catch {
    set("failed");
  }
}

/**
 * Swap the new version in and reload the page into it. The swap can take the
 * browser seconds, and the player may have started a game meanwhile, so `isSafe`
 * is asked again right before the reload. If it is not, the update stays ready.
 */
export function applyUpdate(isSafe: () => boolean): void {
  if (status === "updating") {
    return;
  }
  const finish = () => {
    if (!isSafe()) {
      set("ready");
      return;
    }
    try {
      sessionStorage.setItem(UPDATED_KEY, "1");
    } catch {
      // The update goes on without a note after it.
    }
    location.reload();
  };
  const waiting = registration?.waiting;
  // Swapped in already, by another tab or before a game got in the way.
  if (!waiting) {
    finish();
    return;
  }
  set("updating");
  waiting.addEventListener("statechange", () => {
    if (waiting.state === "activated") {
      finish();
    }
  });
  waiting.postMessage({ type: "SKIP_WAITING" });
}
