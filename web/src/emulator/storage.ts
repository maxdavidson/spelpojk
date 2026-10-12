/**
 * Persistence for the browser frontend.
 *
 * IndexedDB rather than localStorage: a Game Boy ROM is up to 8 MB and a
 * cartridge save 128 KB, and localStorage's ~5 MB quota is both too small and
 * synchronous. Battery saves are the reason this module exists at all — a
 * player who closes the tab mid-game expects their save to still be there.
 *
 * The schema deliberately stores the ROM next to its save: a battery file
 * only means anything alongside the exact ROM it was written by.
 */

const DB_NAME = "spelpojk";
const DB_VERSION = 1;
const STORE_ROMS = "roms";
const STORE_STATE = "state";

export interface StoredRom {
  id: string;
  name: string;
  size: number;
  addedAt: number;
  bytes: ArrayBuffer;
}

export interface StoredState {
  romId: string;
  battery: ArrayBuffer;
  savedAt: number;
}

function openDb(): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    if (typeof indexedDB === "undefined") {
      reject(new Error("IndexedDB is not available in this browser"));
      return;
    }
    const request = indexedDB.open(DB_NAME, DB_VERSION);
    request.onupgradeneeded = () => {
      const db = request.result;
      if (!db.objectStoreNames.contains(STORE_ROMS)) {
        // `id` is the key so re-importing the same ROM overwrites, rather
        // than accumulating a duplicate row per import.
        db.createObjectStore(STORE_ROMS, { keyPath: "id" });
      }
      if (!db.objectStoreNames.contains(STORE_STATE)) {
        db.createObjectStore(STORE_STATE, { keyPath: "romId" });
      }
    };
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error ?? new Error("IndexedDB open failed"));
  });
}

function tx<T>(
  store: string,
  mode: IDBTransactionMode,
  body: (s: IDBObjectStore) => IDBRequest<T>,
): Promise<T> {
  return openDb().then(
    (db) =>
      new Promise<T>((resolve, reject) => {
        const transaction = db.transaction(store, mode);
        const request = body(transaction.objectStore(store));
        request.onsuccess = () => resolve(request.result);
        request.onerror = () => reject(request.error ?? new Error("IndexedDB request failed"));
        transaction.oncomplete = () => db.close();
      }),
  );
}

/** FNV-1a over every byte, from one seed. Not cryptographic. */
function fnv1a(bytes: Uint8Array, seed: number): number {
  let h = seed >>> 0;
  for (const byte of bytes) {
    h ^= byte;
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h;
}

/**
 * A stable id for a ROM: a hash of its bytes, so the same file is one row and
 * one save. This id is also the key of the battery save, so it must not
 * change between sessions.
 */
export async function romId(bytes: Uint8Array): Promise<string> {
  // `subtle.digest` is unavailable on insecure (plain HTTP) origins. The
  // fallback hashes every byte, not just the length: two equal-sized ROMs must
  // not share an id, or one game would load the other's save.
  if (!globalThis.crypto?.subtle) {
    const hex = (n: number) => n.toString(16).padStart(8, "0");
    return `fnv-${bytes.length}-${hex(fnv1a(bytes, 0x811c9dc5))}${hex(fnv1a(bytes, 0x9747b28c))}`;
  }
  const digest = await globalThis.crypto.subtle.digest("SHA-256", bytes as unknown as BufferSource);
  return Array.from(new Uint8Array(digest))
    .map((b) => b.toString(16).padStart(2, "0"))
    .join("");
}

export async function saveRom(name: string, bytes: Uint8Array): Promise<string> {
  const id = await romId(bytes);
  const copy = bytes.slice();
  await tx(STORE_ROMS, "readwrite", (store) =>
    store.put({
      id,
      name,
      size: copy.byteLength,
      addedAt: Date.now(),
      bytes: copy.buffer,
    } satisfies StoredRom),
  );
  return id;
}

export async function listRoms(): Promise<StoredRom[]> {
  const all = await tx<StoredRom[]>(STORE_ROMS, "readonly", (store) => store.getAll());
  return all.sort((a, b) => b.addedAt - a.addedAt);
}

export async function loadRom(id: string): Promise<StoredRom | undefined> {
  return tx<StoredRom | undefined>(STORE_ROMS, "readonly", (store) => store.get(id));
}

export async function deleteRom(id: string): Promise<void> {
  await tx(STORE_ROMS, "readwrite", (store) => store.delete(id));
  await tx(STORE_STATE, "readwrite", (store) => store.delete(id));
}

export async function saveState(romId: string, battery: Uint8Array): Promise<void> {
  const copy = battery.slice();
  await tx(STORE_STATE, "readwrite", (store) =>
    store.put({
      romId,
      battery: copy.buffer,
      savedAt: Date.now(),
    } satisfies StoredState),
  );
}

export async function loadState(romId: string): Promise<StoredState | undefined> {
  return tx<StoredState | undefined>(STORE_STATE, "readonly", (store) => store.get(romId));
}

export async function deleteState(romId: string): Promise<void> {
  await tx(STORE_STATE, "readwrite", (store) => store.delete(romId));
}

/** Approximate bytes in use, for the storage readout in settings. */
export async function storageEstimate(): Promise<{ usage: number; quota: number }> {
  if (!navigator.storage?.estimate) return { usage: 0, quota: 0 };
  const { usage = 0, quota = 0 } = await navigator.storage.estimate();
  return { usage, quota };
}
