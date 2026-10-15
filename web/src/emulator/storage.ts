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

interface StoredState {
  romId: string;
  battery: ArrayBuffer;
  savedAt: number;
}

/**
 * The one connection every call shares. It is cleared when it closes or fails,
 * so the next call opens a fresh one.
 */
let connection: Promise<IDBDatabase> | undefined;

function openDb(): Promise<IDBDatabase> {
  connection ??= new Promise<IDBDatabase>((resolve, reject) => {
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
    request.onsuccess = () => {
      const db = request.result;
      // A tab that upgrades the schema must not wait on this one, so close on
      // `versionchange`. `onclose` covers the browser closing the connection
      // itself, for example when the user clears site data. Either way the
      // next call reopens. `blocked` is not handled: this connection never
      // holds up an upgrade, so that event cannot fire for it.
      db.onversionchange = () => {
        db.close();
        connection = undefined;
      };
      db.onclose = () => {
        connection = undefined;
      };
      resolve(db);
    };
    request.onerror = () =>
      reject(request.error ?? new Error("IndexedDB open failed"));
  }).catch((error: unknown) => {
    // A failed open is not cached, so a later call can try again.
    connection = undefined;
    throw error;
  });
  return connection;
}

/**
 * Run one transaction over `stores` and resolve with `body`'s request result,
 * but only once the transaction has committed. A request's success fires before
 * its write is durable, so resolving on it would report a save the browser can
 * still abort.
 */
function transact<T>(
  stores: string | string[],
  mode: IDBTransactionMode,
  body: (transaction: IDBTransaction) => IDBRequest<T>,
): Promise<T> {
  return openDb().then(
    (db) =>
      new Promise<T>((resolve, reject) => {
        const transaction = db.transaction(stores, mode);
        const request = body(transaction);
        request.onerror = () =>
          reject(request.error ?? new Error("IndexedDB request failed"));
        // A failed request fires `error` on the transaction, then aborts it with
        // the request's error in `transaction.error`. Handling `abort` therefore
        // catches failures in any request in the transaction, not just `request`.
        transaction.onabort = () =>
          reject(
            transaction.error ?? new Error("IndexedDB transaction was aborted"),
          );
        transaction.oncomplete = () => resolve(request.result);
      }),
  );
}

/** FNV-1a over every byte, from two seeds in one pass. Not cryptographic. */
function fnv1aPair(
  bytes: Uint8Array,
  seedA: number,
  seedB: number,
): [number, number] {
  // The lanes stay signed 32-bit values until the end. `Math.imul` already
  // keeps only the low 32 bits, so this is the same arithmetic as converting
  // with `>>> 0` on every step. This is an indexed loop, not for-of, because
  // that was the fastest form measured in V8 on an 8 MiB ROM.
  let a = seedA | 0;
  let b = seedB | 0;
  for (let i = 0; i < bytes.length; i += 1) {
    const byte = bytes[i] ?? 0;
    a = Math.imul(a ^ byte, 0x01000193);
    b = Math.imul(b ^ byte, 0x01000193);
  }
  return [a >>> 0, b >>> 0];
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
    const [a, b] = fnv1aPair(bytes, 0x811c9dc5, 0x9747b28c);
    const hex = (n: number) => n.toString(16).padStart(8, "0");
    return `fnv-${bytes.length}-${hex(a)}${hex(b)}`;
  }
  const digest = await globalThis.crypto.subtle.digest(
    "SHA-256",
    bytes as unknown as BufferSource,
  );
  return Array.from(new Uint8Array(digest))
    .map((b) => b.toString(16).padStart(2, "0"))
    .join("");
}

export async function saveRom(
  name: string,
  bytes: Uint8Array,
): Promise<string> {
  const id = await romId(bytes);
  // Copy into a buffer of exactly this length. A view over a larger buffer
  // would be stored with all of that buffer.
  const copy = bytes.slice();
  await transact(STORE_ROMS, "readwrite", (tx) =>
    tx.objectStore(STORE_ROMS).put({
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
  const all = await transact<StoredRom[]>(STORE_ROMS, "readonly", (tx) =>
    tx.objectStore(STORE_ROMS).getAll(),
  );
  return all.sort((a, b) => b.addedAt - a.addedAt);
}

export async function loadRom(id: string): Promise<StoredRom | undefined> {
  return transact<StoredRom | undefined>(STORE_ROMS, "readonly", (tx) =>
    tx.objectStore(STORE_ROMS).get(id),
  );
}

export async function deleteRom(id: string): Promise<void> {
  // One transaction over both stores, so a ROM and its save are removed
  // together or not at all.
  await transact([STORE_ROMS, STORE_STATE], "readwrite", (tx) => {
    tx.objectStore(STORE_STATE).delete(id);
    return tx.objectStore(STORE_ROMS).delete(id);
  });
}

export async function saveState(
  id: string,
  battery: Uint8Array,
): Promise<void> {
  const copy = battery.slice();
  await transact(STORE_STATE, "readwrite", (tx) =>
    tx.objectStore(STORE_STATE).put({
      romId: id,
      battery: copy.buffer,
      savedAt: Date.now(),
    } satisfies StoredState),
  );
}

export async function loadState(id: string): Promise<StoredState | undefined> {
  return transact<StoredState | undefined>(STORE_STATE, "readonly", (tx) =>
    tx.objectStore(STORE_STATE).get(id),
  );
}

export async function deleteState(id: string): Promise<void> {
  await transact(STORE_STATE, "readwrite", (tx) =>
    tx.objectStore(STORE_STATE).delete(id),
  );
}
