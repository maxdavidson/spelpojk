/**
 * The library: the page shown when no game is running. It lists the ROMs stored
 * in this browser, each with its cartridge details and the picture of its
 * automatic save, and starts them. Tapping a row plays it; swiping a row to the
 * left reveals Delete, which still asks before it removes anything. A long press
 * or a right-click opens the game's menu: its save, and Delete again. Files are added
 * with the Add button, or by dropping them anywhere on the page.
 *
 * Archives are unpacked on import (see `zip.ts`), and the library holds the bare
 * ROM. Its battery save is keyed by a hash of those bytes, so the same save is
 * found whether the game arrives as a `.gb` or inside a `.zip`, and playing a
 * stored ROM never needs the Compression Streams API.
 */
import { useCallback, useRef, useState } from "react";
import { readCartridge } from "../emulator/cartridge";
import { loadRom, saveRom } from "../emulator/storage";
import { readRomFromFile } from "../emulator/zip";
import { AboutSheet } from "./AboutSheet";
import { gameName } from "./format";
import { GameSheet } from "./GameSheet";
import { InfoIcon } from "./icons";
import { RomRow } from "./RomRow";
import { SwipeRow } from "./SwipeRow";
import { useLibrary } from "./useLibrary";
import { updateNow, useAutoUpdate } from "./useUpdate";

interface RomPickerProps {
  /**
   * Called synchronously from the tap that opens the file picker or plays a
   * stored ROM, so audio can start inside the gesture (see `GameSession.ts`).
   */
  onGesture: () => void;
  onRom: (name: string, bytes: Uint8Array) => void;
  onError: (message: string) => void;
  /** An error is showing, which an update must not reload away. */
  hasError: boolean;
}

export function RomPicker({
  onGesture,
  onRom,
  onError,
  hasError,
}: RomPickerProps) {
  const update = useAutoUpdate(!hasError);
  const [dragging, setDragging] = useState(false);
  const [busy, setBusy] = useState(false);
  // The row whose Delete action is showing, after a swipe, if any.
  const [revealed, setRevealed] = useState<string | null>(null);
  // The ROM whose Delete is waiting for confirmation, if any.
  const [confirming, setConfirming] = useState<string | null>(null);
  // The ROM whose menu is open, if any.
  const [menu, setMenu] = useState<string | null>(null);
  const [showInfo, setShowInfo] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);

  const report = useCallback(
    (cause: unknown) => {
      onError(cause instanceof Error ? cause.message : String(cause));
    },
    [onError],
  );

  const { entries, refresh, remove } = useLibrary(report);
  const menuRom = entries?.find(({ rom }) => rom.id === menu)?.rom;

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
        // A file the engine would not boot is refused here, before it is stored,
        // so it never becomes a library row that fails on Play.
        if ((await readCartridge(rom.bytes)) === null) {
          throw new Error(`${rom.name} is not a Game Boy ROM.`);
        }
        // Keeping the ROM is best-effort: a full or private-mode store must not
        // stop the game from running. The error overlay is not used here, since
        // it would cover the game.
        await saveRom(rom.name, rom.bytes).catch((cause: unknown) => {
          console.warn("ROM not kept for next time:", cause);
        });
        // `onRom` starts the game, which replaces this library, so it does not
        // need reloading here.
        onRom(rom.name, rom.bytes);
      }),
    [run, onRom],
  );

  const play = useCallback(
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

  return (
    <div
      className="overlay library"
      onDragOver={(event) => {
        event.preventDefault();
        setDragging(true);
      }}
      onDragLeave={(event) => {
        // Moving onto a child element is not leaving the library.
        const next = event.relatedTarget;
        if (!(next instanceof Node && event.currentTarget.contains(next))) {
          setDragging(false);
        }
      }}
      onDrop={(event) => {
        // The whole page takes the drop: a drop on the text would otherwise make
        // the browser open the file in this page and lose the session.
        event.preventDefault();
        setDragging(false);
        const file = event.dataTransfer.files[0];
        if (file) {
          void accept(file);
        }
      }}
    >
      <div className="library-page" data-over={dragging}>
        <header className="library-head">
          <h1 className="brand">
            <img className="brand-mark" src="./favicon.svg" alt="" />
            <img className="brand-word" src="./wordmark.svg" alt="spelpojk" />
          </h1>
          <div className="library-actions">
            <button
              className="icon-button"
              aria-label="About"
              onClick={() => setShowInfo(true)}
            >
              <InfoIcon />
            </button>
            <button
              className="btn-primary"
              disabled={busy}
              onClick={() => {
                // The gesture covers the audio start; the picker opens after it.
                onGesture();
                inputRef.current?.click();
              }}
            >
              {busy ? "Loading…" : "Add ROM"}
            </button>
          </div>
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
        </header>

        <div role="status">
          {update === "ready" && (
            <div className="update">
              <span>A new version is ready.</span>
              <button className="chip" disabled={busy} onClick={updateNow}>
                Update
              </button>
            </div>
          )}
          {update === "updating" && <div className="update">Updating…</div>}
          {update === "updated" && (
            <div className="update">Updated to the latest version.</div>
          )}
        </div>

        {entries?.length === 0 && (
          <div className="library-empty">
            <h2>No games yet</h2>
            <p>
              Add a .gb, .gbc or .zip file, or drop one here. It stays on this
              device.
            </p>
          </div>
        )}
        {entries !== null && entries.length > 0 && (
          <ul className="rom-list">
            {entries.map(({ rom, savedAt, picture }) => (
              <li key={rom.id}>
                <SwipeRow
                  label={`Play ${gameName(rom.name)}`}
                  open={revealed === rom.id}
                  onOpenChange={(open) => {
                    setRevealed(open ? rom.id : null);
                    if (!open && confirming === rom.id) {
                      setConfirming(null);
                    }
                  }}
                  onTap={() => {
                    onGesture();
                    void play(rom.id);
                  }}
                  onDeleteKey={() => setConfirming(rom.id)}
                  onMenu={() => {
                    if (busy) {
                      return;
                    }
                    setRevealed(null);
                    setConfirming(null);
                    setMenu(rom.id);
                  }}
                  action={
                    <button
                      className="swipe-delete"
                      aria-label={`Delete ${gameName(rom.name)}`}
                      disabled={busy}
                      onClick={() => setConfirming(rom.id)}
                    >
                      Delete
                    </button>
                  }
                >
                  <RomRow rom={rom} savedAt={savedAt} picture={picture} />
                </SwipeRow>
                {confirming === rom.id && (
                  <div className="confirm">
                    <span className="confirm-text">
                      <span className="confirm-name">{gameName(rom.name)}</span>
                      <span className="confirm-question">
                        Delete this game and its save?
                      </span>
                    </span>
                    <button
                      className="btn-row"
                      onClick={() => {
                        setConfirming(null);
                        setRevealed(null);
                      }}
                    >
                      Keep
                    </button>
                    <button
                      className="btn-row btn-danger"
                      onClick={() => {
                        setConfirming(null);
                        setRevealed(null);
                        remove(rom.id);
                      }}
                    >
                      Delete
                    </button>
                  </div>
                )}
              </li>
            ))}
          </ul>
        )}
      </div>

      {menuRom && (
        <GameSheet
          rom={menuRom}
          onClose={() => setMenu(null)}
          onImported={refresh}
          onDelete={() => {
            setMenu(null);
            remove(menuRom.id);
          }}
          onError={report}
        />
      )}
      {showInfo && <AboutSheet onClose={() => setShowInfo(false)} />}
    </div>
  );
}
