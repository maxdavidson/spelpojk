/**
 * ROM picker: drag-and-drop, file input, and the previously imported library.
 *
 * The library matters on a phone, where the browser's file picker is the
 * worst way to load a ROM twice. Persisted through `storage.ts`, so a player
 * who imports a ROM once can return to it from the home screen.
 *
 * Archives are unpacked on import (see `zip.ts`): the ROM is stored bare, so
 * the battery is keyed by the ROM's own name and playing it again later does
 * not depend on the Compression Streams API being available that session.
 */
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  deleteRom,
  listRoms,
  loadRom,
  saveRom,
  type StoredRom,
} from "../emulator/storage";
import { canInflateZips, readRomFromFile } from "../emulator/zip";

interface RomPickerProps {
  onRom: (name: string, bytes: Uint8Array) => void;
  onError: (message: string) => void;
}

function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function RomPicker({ onRom, onError }: RomPickerProps) {
  const [roms, setRoms] = useState<StoredRom[]>([]);
  const [dragging, setDragging] = useState(false);
  const [busy, setBusy] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);
  // Read once: whether this browser can inflate a zip is a fixed property of
  // the browser, so it belongs in state rather than being asked per import.
  const canInflate = useMemo(canInflateZips, []);

  const refresh = useCallback(() => {
    listRoms().then(setRoms).catch((error: unknown) => {
      onError(error instanceof Error ? error.message : String(error));
    });
  }, [onError]);

  useEffect(refresh, [refresh]);

  const accept = useCallback(
    async (file: File) => {
      setBusy(true);
      try {
        const rom = await readRomFromFile(file);
        await saveRom(rom.name, rom.bytes);
        setRoms(await listRoms());
        onRom(rom.name, rom.bytes);
      } catch (error) {
        onError(error instanceof Error ? error.message : String(error));
      } finally {
        setBusy(false);
      }
    },
    [onError, onRom],
  );

  const loadStored = useCallback(
    async (id: string) => {
      setBusy(true);
      try {
        const stored = await loadRom(id);
        if (!stored) throw new Error("That ROM is no longer stored");
        onRom(stored.name, new Uint8Array(stored.bytes));
      } catch (error) {
        onError(error instanceof Error ? error.message : String(error));
      } finally {
        setBusy(false);
      }
    },
    [onError, onRom],
  );

  return (
    <div className="overlay">
      <div>
        <h2>Load a game</h2>
        <p>
          Pick a <code>.gb</code> or <code>.gbc</code> ROM — or a{" "}
          <code>.zip</code> containing one. Nothing leaves your device: the
          file is unpacked and stored in this browser's IndexedDB.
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

        <div
          className="dropzone"
          data-over={dragging}
          onDragOver={(event) => {
            event.preventDefault();
            setDragging(true);
          }}
          onDragLeave={() => setDragging(false)}
          onDrop={(event) => {
            event.preventDefault();
            setDragging(false);
            const file = event.dataTransfer.files[0];
            if (file) void accept(file);
          }}
        >
          <input
            ref={inputRef}
            type="file"
            accept=".gb,.gbc,.zip,application/octet-stream,application/zip"
            hidden
            onChange={(event) => {
              const file = event.target.files?.[0];
              if (file) void accept(file);
              // Reset so picking the same file twice still fires a change.
              event.target.value = "";
            }}
          />
          <button
            className="btn-primary"
            disabled={busy}
            onClick={() => inputRef.current?.click()}
          >
            {busy ? "Loading…" : "Choose ROM file"}
          </button>
        </div>

        {roms.length > 0 && (
          <>
            <h2 style={{ marginTop: 24, fontSize: 16 }}>Your library</h2>
            <ul className="rom-list">
              {roms.map((rom) => (
                <li key={rom.id}>
                  <span className="name" title={rom.name}>
                    {rom.name}
                  </span>
                  <span className="meta">{formatSize(rom.size)}</span>
                  <button
                    className="btn-ghost"
                    onClick={() => void loadStored(rom.id)}
                    disabled={busy}
                  >
                    Play
                  </button>
                  <button
                    className="btn-ghost"
                    aria-label={`Delete ${rom.name}`}
                    onClick={() => {
                      void deleteRom(rom.id).then(refresh);
                    }}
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
