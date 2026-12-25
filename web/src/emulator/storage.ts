/**
 * Persistence for the browser frontend.
 *
 * IndexedDB rather than localStorage: a Game Boy ROM is up to 8 MB and a
 * cartridge save 128 KB, and localStorage's ~5 MB quota is both too small and
 * synchronous. Battery saves are the reason this module exists at all — a
 * player who closes the tab mid-game expects their save to still be there. The
 * automatic save state goes in the same record, for the same reason.
 *
 * The schema keeps the ROM next to its save: a battery file only means anything
 * alongside the exact ROM it was written by. It also keeps the library's small
 * parts apart from the large ones: the ROM's bytes and the save state are read
 * only when a game starts, so listing the library reads metadata and pictures.
 */

import { readCartridge, type CartridgeInfo } from "./cartridge";

const DB_NAME = "spelpojk";
const DB_VERSION = 2;
/** One row per ROM, without its bytes: name, size, when it was added. */
const STORE_ROMS = "roms";
/** The ROM's bytes, one row per ROM. */
const STORE_ROM_BYTES = "romBytes";
/** One row per ROM: the battery save and the automatic save state. */
const STORE_STATE = "state";
/** One row per ROM: the picture of its automatic save. */
const STORE_THUMBS = "thumbs";

/** A ROM in the library: everything but its bytes. */
export interface StoredRom {
  id: string;
  name: string;
  size: number;
  addedAt: number;
  /**
   * What the header says. Undefined for a ROM stored before it was read, and
   * null for bytes the engine would not boot.
   */
  cartridge?: CartridgeInfo | null;
}

/**
 * A ROM's progress: its battery save, and its slot-0 save state. Both come from
 * one snapshot of the game, so they always belong to the same moment. A record
 * from before save states has no `slot0`.
 */
export interface StoredProgress {
  romId: string;
  battery: ArrayBuffer;
  savedAt: number;
  slot0?: {
    state: ArrayBuffer;
    savedAt: number;
  };
}

/**
 * What the library shows of a ROM's save: when it was made, and its picture as
 * PNG. An imported save has no picture until the game is next saved.
 */
export interface StoredPicture {
  romId: string;
  thumb: Blob | null;
  savedAt: number;
}

/** The shape version 1 used, where a ROM row held its bytes and a save held its picture. */
interface StoredRomV1 extends StoredRom {
  bytes?: ArrayBuffer;
}

interface StoredProgressV1 extends StoredProgress {
  slot0?: StoredProgress["slot0"] & { thumb?: Blob };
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
    // Set once `blocked` has failed this call. The open can still complete later,
    // when the older tab closes, and then nothing is waiting for its connection.
    let abandoned = false;
    request.onblocked = () => {
      abandoned = true;
      reject(
        new Error(
          "Another SPELPOJK tab is open with an older version. Close it, then reload this one.",
        ),
      );
    };
    request.onupgradeneeded = (event) => {
      const db = request.result;
      if (!db.objectStoreNames.contains(STORE_ROMS)) {
        // `id` is the key so re-importing the same ROM overwrites, rather
        // than accumulating a duplicate row per import.
        db.createObjectStore(STORE_ROMS, { keyPath: "id" });
      }
      if (!db.objectStoreNames.contains(STORE_ROM_BYTES)) {
        db.createObjectStore(STORE_ROM_BYTES, { keyPath: "id" });
      }
      if (!db.objectStoreNames.contains(STORE_STATE)) {
        db.createObjectStore(STORE_STATE, { keyPath: "romId" });
      }
      if (!db.objectStoreNames.contains(STORE_THUMBS)) {
        db.createObjectStore(STORE_THUMBS, { keyPath: "romId" });
      }
      const upgrade = request.transaction;
      if (upgrade && event.oldVersion === 1) {
        moveVersion1Data(upgrade);
      }
    };
    request.onsuccess = () => {
      const db = request.result;
      if (abandoned) {
        db.close();
        return;
      }
      // A tab that upgrades the schema must not wait on this one, so close on
      // `versionchange`. `onclose` covers the browser closing the connection
      // itself, for example when the user clears site data. Either way the
      // next call reopens. `blocked` is handled above: an older tab that does
      // not close on `versionchange` holds the open back, and that must be an
      // error rather than a silent wait.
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
 * Move version 1's data into the version 2 stores, inside the upgrade
 * transaction: a ROM's bytes out of its metadata row, and a save's picture out
 * of its save record. The upgrade commits as one, so either all of it moves or
 * none does.
 */
function moveVersion1Data(upgrade: IDBTransaction): void {
  const roms = upgrade.objectStore(STORE_ROMS);
  roms.openCursor().onsuccess = (event) => {
    const cursor = (event.target as IDBRequest<IDBCursorWithValue | null>)
      .result;
    if (!cursor) {
      return;
    }
    const { bytes, ...meta } = cursor.value as StoredRomV1;
    if (bytes) {
      upgrade.objectStore(STORE_ROM_BYTES).put({
        id: meta.id,
        bytes,
      } satisfies {
        id: string;
        bytes: ArrayBuffer;
      });
      cursor.update(meta satisfies StoredRom);
    }
    cursor.continue();
  };

  const states = upgrade.objectStore(STORE_STATE);
  states.openCursor().onsuccess = (event) => {
    const cursor = (event.target as IDBRequest<IDBCursorWithValue | null>)
      .result;
    if (!cursor) {
      return;
    }
    const record = cursor.value as StoredProgressV1;
    if (record.slot0?.thumb) {
      upgrade.objectStore(STORE_THUMBS).put({
        romId: record.romId,
        thumb: record.slot0.thumb,
        savedAt: record.slot0.savedAt,
      } satisfies StoredPicture);
      const { thumb: _moved, ...slot0 } = record.slot0;
      cursor.update({ ...record, slot0 } satisfies StoredProgress);
    }
    cursor.continue();
  };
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
  const cartridge = await readCartridge(copy);
  await transact([STORE_ROMS, STORE_ROM_BYTES], "readwrite", (tx) => {
    tx.objectStore(STORE_ROM_BYTES).put({ id, bytes: copy.buffer });
    return tx.objectStore(STORE_ROMS).put({
      id,
      name,
      size: copy.byteLength,
      addedAt: Date.now(),
      cartridge,
    } satisfies StoredRom);
  });
  return id;
}

/** Record what a ROM's header says, for a ROM stored before it was read. */
export async function setCartridge(
  id: string,
  cartridge: CartridgeInfo | null,
): Promise<void> {
  // The read and the write share one readwrite transaction. A deleteRom that
  // commits between two separate transactions would otherwise be undone by a
  // put of the row it had just removed.
  await transact<StoredRom | undefined>(STORE_ROMS, "readwrite", (tx) => {
    const store = tx.objectStore(STORE_ROMS);
    const read = store.get(id);
    read.onsuccess = () => {
      const meta = read.result as StoredRom | undefined;
      if (meta) {
        store.put({ ...meta, cartridge } satisfies StoredRom);
      }
    };
    return read;
  });
}

/** Every ROM in the library, without its bytes. */
export async function listRoms(): Promise<StoredRom[]> {
  return transact<StoredRom[]>(STORE_ROMS, "readonly", (tx) =>
    tx.objectStore(STORE_ROMS).getAll(),
  );
}

/** A ROM with its bytes, for starting it. */
export async function loadRom(
  id: string,
): Promise<(StoredRom & { bytes: ArrayBuffer }) | undefined> {
  const [meta, file] = await Promise.all([
    transact<StoredRom | undefined>(STORE_ROMS, "readonly", (tx) =>
      tx.objectStore(STORE_ROMS).get(id),
    ),
    transact<{ id: string; bytes: ArrayBuffer } | undefined>(
      STORE_ROM_BYTES,
      "readonly",
      (tx) => tx.objectStore(STORE_ROM_BYTES).get(id),
    ),
  ]);
  if (!meta || !file) {
    return undefined;
  }
  return { ...meta, bytes: file.bytes };
}

export async function deleteRom(id: string): Promise<void> {
  // One transaction over every store, so a ROM and its saves are removed
  // together or not at all.
  await transact(
    [STORE_ROMS, STORE_ROM_BYTES, STORE_STATE, STORE_THUMBS],
    "readwrite",
    (tx) => {
      tx.objectStore(STORE_STATE).delete(id);
      tx.objectStore(STORE_THUMBS).delete(id);
      tx.objectStore(STORE_ROM_BYTES).delete(id);
      return tx.objectStore(STORE_ROMS).delete(id);
    },
  );
}

/**
 * Write a ROM's progress. `slot0` is omitted for a battery-only save. The battery
 * and the save state are written in one transaction, so they never disagree.
 * The library picture is written after them, in its own transaction: some
 * browsers refuse to store a Blob, and that must not cost the save. A picture
 * that fails to save leaves the previous one in place.
 */
export async function saveProgress(
  id: string,
  battery: Uint8Array,
  slot0?: { state: Uint8Array; thumb: Blob | null },
): Promise<void> {
  const now = Date.now();
  const record: StoredProgress = {
    romId: id,
    battery: battery.slice().buffer,
    savedAt: now,
    ...(slot0
      ? { slot0: { state: slot0.state.slice().buffer, savedAt: now } }
      : {}),
  };
  await transact(STORE_STATE, "readwrite", (tx) =>
    tx.objectStore(STORE_STATE).put(record),
  );
  if (slot0?.thumb) {
    const thumb = slot0.thumb;
    await transact(STORE_THUMBS, "readwrite", (tx) =>
      tx.objectStore(STORE_THUMBS).put({
        romId: id,
        thumb,
        savedAt: now,
      } satisfies StoredPicture),
    ).catch((cause: unknown) => {
      console.warn("picture not kept for the library:", cause);
    });
  }
}

/**
 * Replace a ROM's progress with a battery save from a file. The automatic save
 * state goes, since it holds the old battery: a start resumes the state, and the
 * imported save would never be seen.
 */
export async function importBattery(
  id: string,
  battery: Uint8Array,
): Promise<void> {
  const savedAt = Date.now();
  await transact([STORE_STATE, STORE_THUMBS], "readwrite", (tx) => {
    tx.objectStore(STORE_THUMBS).put({
      romId: id,
      thumb: null,
      savedAt,
    } satisfies StoredPicture);
    return tx.objectStore(STORE_STATE).put({
      romId: id,
      battery: battery.slice().buffer,
      savedAt,
    } satisfies StoredProgress);
  });
}

export async function loadProgress(
  id: string,
): Promise<StoredProgress | undefined> {
  return transact<StoredProgress | undefined>(STORE_STATE, "readonly", (tx) =>
    tx.objectStore(STORE_STATE).get(id),
  );
}

async function deleteProgress(id: string): Promise<void> {
  await transact(STORE_STATE, "readwrite", (tx) =>
    tx.objectStore(STORE_STATE).delete(id),
  );
}

/**
 * The saved progress for a ROM, or undefined if it has none.
 *
 * Progress is keyed by the ROM's content hash. Battery saves from before that
 * were filed under the file name, so the first open moves one across. Errors
 * propagate on purpose: progress that cannot be read must stop the game from
 * starting, or the first save would write a fresh one over the real one.
 */
export async function loadGameProgress(
  key: string,
  name: string,
): Promise<StoredProgress | undefined> {
  const stored = await loadProgress(key);
  if (stored) {
    return stored;
  }
  const legacy = await loadProgress(name);
  if (!legacy) {
    return undefined;
  }
  await saveProgress(key, new Uint8Array(legacy.battery));
  // The copy under the hash is in place. A legacy row that cannot be deleted is
  // only clutter, so its failure does not block the game.
  await deleteProgress(name).catch(() => undefined);
  return loadProgress(key);
}

/** The time and picture of each ROM's save, keyed by ROM. */
export async function listPictures(): Promise<Map<string, StoredPicture>> {
  const all = await transact<StoredPicture[]>(STORE_THUMBS, "readonly", (tx) =>
    tx.objectStore(STORE_THUMBS).getAll(),
  );
  return new Map(all.map((picture) => [picture.romId, picture]));
}
