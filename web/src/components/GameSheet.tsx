/**
 * A game's menu in the library: its battery save, out to a file and in from one,
 * and deleting the game.
 *
 * The save is read when the menu opens, so Export has the bytes at hand when it is
 * tapped: a download that starts after a wait may be blocked.
 */
import { useCallback, useEffect, useRef, useState } from "react";
import { downloadFile, isSaveLength } from "../emulator/saveFile";
import {
  importBattery,
  loadGameProgress,
  type StoredProgress,
  type StoredRom,
} from "../emulator/storage";
import { formatSavedAt, formatSize, gameName } from "./format";
import { Sheet } from "./Sheet";

export function GameSheet({
  rom,
  onClose,
  onImported,
  onDelete,
  onError,
}: {
  rom: StoredRom;
  onClose: () => void;
  onImported: () => void;
  onDelete: () => void;
  onError: (cause: unknown) => void;
}) {
  const { id, name, cartridge } = rom;
  const hasBattery = cartridge?.battery ?? false;
  // Undefined until it is read, and null for a game without a save.
  const [progress, setProgress] = useState<StoredProgress | null>();
  // A save that would replace the one there is, waiting for a second tap.
  const [pending, setPending] = useState<Uint8Array | null>(null);
  const [imported, setImported] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);
  const closeRef = useRef<HTMLButtonElement>(null);

  // The dialog would focus the first button that is enabled, which is Delete
  // until the save is read, and always for a game without a battery.
  useEffect(() => closeRef.current?.focus(), []);

  const read = useCallback(
    () =>
      loadGameProgress(id, name).then((stored) => setProgress(stored ?? null)),
    [id, name],
  );

  useEffect(() => {
    read().catch(onError);
  }, [read, onError]);

  const replace = async (battery: Uint8Array) => {
    setPending(null);
    try {
      await importBattery(id, battery);
      await read();
      setImported(true);
      onImported();
    } catch (cause) {
      onError(cause);
    }
  };

  const choose = async (file: File) => {
    setImported(false);
    setPending(null);
    try {
      const ramBytes = cartridge?.ramBytes ?? 0;
      if (!isSaveLength(file.size, ramBytes)) {
        throw new Error(
          `${file.name} is not a save for this game. It is ${formatSize(file.size)}, and this cartridge saves ${formatSize(ramBytes)}.`,
        );
      }
      const battery = new Uint8Array(await file.arrayBuffer());
      if (progress) {
        setPending(battery);
      } else {
        await replace(battery);
      }
    } catch (cause) {
      onError(cause);
    }
  };

  let status = "No save yet";
  if (progress === undefined) {
    status = "Reading the save…";
  } else if (imported) {
    status = "Save imported. The game will start from its title screen.";
  } else if (progress) {
    status = `Saved ${formatSavedAt(progress.savedAt)}`;
  }

  return (
    <Sheet title={gameName(name)} onClose={onClose}>
      <p role="status">{status}</p>
      <div className="menu-list">
        {hasBattery && (
          <>
            <button
              className="btn-row"
              disabled={!progress}
              onClick={() => {
                if (progress) {
                  downloadFile(`${gameName(name)}.sav`, progress.battery);
                }
              }}
            >
              Export save
            </button>
            <button
              className={pending ? "btn-row btn-danger" : "btn-row"}
              disabled={progress === undefined}
              onClick={() =>
                pending ? void replace(pending) : inputRef.current?.click()
              }
            >
              {pending ? "Replace the save you have?" : "Import save"}
            </button>
            {/* No `accept`: iOS dims files whose extension it does not know. */}
            <input
              ref={inputRef}
              type="file"
              hidden
              onChange={(event) => {
                const file = event.target.files?.[0];
                if (file) {
                  void choose(file);
                }
                // Reset so picking the same file twice still fires a change.
                event.target.value = "";
              }}
            />
          </>
        )}
        <button
          className="btn-row btn-danger"
          onClick={() => (confirmDelete ? onDelete() : setConfirmDelete(true))}
        >
          {confirmDelete ? "Delete the game and its save?" : "Delete game"}
        </button>
        <button ref={closeRef} className="btn-row" onClick={onClose}>
          Close
        </button>
      </div>
      <p className="note sheet-foot">
        {hasBattery
          ? "The save file holds what you saved inside the game, not the exact spot you left it."
          : "This cartridge has no battery, so there is no save file to export or import."}
      </p>
    </Sheet>
  );
}
