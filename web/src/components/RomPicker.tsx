/**
 * ROM picker: drag-and-drop, file input, and the previously imported library.
 *
 * The library matters on a phone, where the browser's file picker is the
 * worst way to load a ROM twice. Persisted through `storage.ts`, so a player
 * who imports a ROM once can return to it from the home screen.
 *
 * Archives are unpacked on import (see `zip.ts`), and the library holds the
 * bare ROM. Its battery save is keyed by a hash of those bytes, so the same
 * save is found whether the game arrives as a `.gb` or inside a `.zip`, and
 * playing a stored ROM never needs the Compression Streams API.
 */
import { useCallback, useEffect, useRef, useState } from "react";
import {
  deleteRom,
  listRoms,
  loadRom,
  saveRom,
  type StoredRom,
} from "../emulator/storage";
import { canInflateZips, readRomFromFile } from "../emulator/zip";

interface RomPickerProps {
  /**
   * Called synchronously from the tap that opens the picker or plays a stored
   * ROM, so audio can start inside the gesture (see `App.tsx`).
   */
  onGesture: () => void;
  onRom: (name: string, bytes: Uint8Array) => void;
  onError: (message: string) => void;
}

function formatSize(bytes: number): string {
  if (bytes < 1024) {
    return `${bytes} B`;
  }
  if (bytes < 1024 * 1024) {
    return `${(bytes / 1024).toFixed(0)} KB`;
  }
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function RomPicker({ onGesture, onRom, onError }: RomPickerProps) {
  const [roms, setRoms] = useState<StoredRom[]>([]);
  const [dragging, setDragging] = useState(false);
  const [busy, setBusy] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);
  // Read once on mount: whether this browser can inflate a zip does not change
  // while the page is open.
  const [canInflate] = useState(canInflateZips);

  const report = useCallback(
    (cause: unknown) => {
      onError(cause instanceof Error ? cause.message : String(cause));
    },
    [onError],
  );

  const refresh = useCallback(() => {
    listRoms().then(setRoms).catch(report);
  }, [report]);

  useEffect(refresh, [refresh]);

  // One import or library load at a time. A second drop can arrive while the
  // first is still reading, and it must not start a second game.
  const run = useCallback(
    async (task: () => Promise<void>) => {
      if (busy) {
        return;
      }
      setBusy(true);
      try {
        await task();
      } catch (cause) {
        report(cause);
      }
      setBusy(false);
    },
    [busy, report],
  );

  const accept = useCallback(
    (file: File) =>
      run(async () => {
        const rom = await readRomFromFile(file);
        // Keeping the ROM is best-effort: a full or private-mode store must not
        // stop the game from running. The error overlay is not used here, since
        // it would cover the game.
        await saveRom(rom.name, rom.bytes).catch((cause: unknown) => {
          console.warn("ROM not kept for next time:", cause);
        });
        // `onRom` starts the game, which replaces this picker, so the library
        // does not need reloading here.
        onRom(rom.name, rom.bytes);
      }),
    [run, onRom],
  );

  const loadStored = useCallback(
    (id: string) =>
      run(async () => {
        const stored = await loadRom(id);
        if (!stored) {
          throw new Error("That ROM is no longer stored");
        }
        onRom(stored.name, new Uint8Array(stored.bytes));
      }),
    [run, onRom],
  );

  const remove = useCallback(
    (id: string) => {
      deleteRom(id).then(refresh).catch(report);
    },
    [refresh, report],
  );

  return (
    <div
      className="overlay library"
      onDragOver={(event) => {
        event.preventDefault();
        setDragging(true);
      }}
      onDragLeave={(event) => {
        // Moving onto a child element is not leaving the picker.
        const next = event.relatedTarget;
        if (!(next instanceof Node && event.currentTarget.contains(next))) {
          setDragging(false);
        }
      }}
      onDrop={(event) => {
        // The whole picker takes the drop, not only the dropzone: a drop on the
        // text beside it would otherwise make the browser open the file in this
        // page and lose the session.
        event.preventDefault();
        setDragging(false);
        const file = event.dataTransfer.files[0];
        if (file) {
          void accept(file);
        }
      }}
    >
      <div className="sheet">
        <h2>Load a game</h2>
        <p>
          Pick a <code>.gb</code> or <code>.gbc</code> ROM — or a{" "}
          <code>.zip</code> containing one. Nothing leaves your device: the file
          is unpacked and stored in this browser's IndexedDB.
        </p>
        {/* Only worth saying when it is true: a browser with no Compression
            Streams API cannot inflate a deflate entry, and finding that out by
            picking a zip and getting an error is a worse first impression. */}
        {!canInflate && (
          <p className="note">
            This browser cannot unzip <code>.zip</code> files — the Compression
            Streams API is missing. Extract the ROM first.
          </p>
        )}

        <div className="dropzone" data-over={dragging}>
          <input
            ref={inputRef}
            type="file"
            accept=".gb,.gbc,.zip,application/octet-stream,application/zip"
            hidden
            onChange={(event) => {
              const file = event.target.files?.[0];
              if (file) {
                void accept(file);
              }
              // Reset so picking the same file twice still fires a change.
              event.target.value = "";
            }}
          />
          <button
            className="btn-primary"
            disabled={busy}
            onClick={() => {
              // The gesture covers the audio start; the picker opens after it.
              onGesture();
              inputRef.current?.click();
            }}
          >
            {busy ? "Loading…" : "Choose ROM file"}
          </button>
        </div>

        {roms.length > 0 && (
          <>
            <h2 className="section-title">Your library</h2>
            <ul className="rom-list">
              {roms.map((rom) => (
                <li key={rom.id}>
                  <span className="name" title={rom.name}>
                    {rom.name}
                  </span>
                  <span className="meta">{formatSize(rom.size)}</span>
                  <button
                    className="btn-primary play"
                    aria-label={`Play ${rom.name}`}
                    onClick={() => {
                      onGesture();
                      void loadStored(rom.id);
                    }}
                    disabled={busy}
                  >
                    Play
                  </button>
                  <button
                    className="btn-icon"
                    aria-label={`Delete ${rom.name}`}
                    onClick={() => remove(rom.id)}
                  >
                    ✕
                  </button>
                </li>
              ))}
            </ul>
          </>
        )}
      </div>
    </div>
  );
}
