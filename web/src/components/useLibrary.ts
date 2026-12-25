/**
 * The stored games, as the library lists them: read when the library opens and
 * after each change.
 */
import { useCallback, useEffect, useRef, useState } from "react";
import { readCartridge } from "../emulator/cartridge";
import {
  deleteRom,
  listPictures,
  listRoms,
  loadRom,
  setCartridge,
  type StoredRom,
} from "../emulator/storage";

/** A ROM as the library shows it. */
export interface Entry {
  readonly rom: StoredRom;
  /** The automatic save's picture, as an object URL, or null without a save. */
  readonly picture: { readonly url: string; readonly savedAt: number } | null;
  /** When the ROM was last used: the later of its import and its last save. */
  readonly lastUsed: number;
}

export function useLibrary(report: (cause: unknown) => void): {
  /** Null until the first read is done, so a full library never shows as empty. */
  entries: readonly Entry[] | null;
  /** Delete a game and its save. */
  remove: (id: string) => void;
} {
  const [entries, setEntries] = useState<readonly Entry[] | null>(null);
  // ROMs whose header has been read this session, so each is read once.
  const inspected = useRef(new Set<string>());

  const refresh = useCallback(() => {
    Promise.all([listRoms(), listPictures()])
      .then(([roms, pictures]) => {
        setEntries(
          roms
            .map((rom): Entry => {
              const picture = pictures.get(rom.id);
              return {
                rom,
                picture: picture
                  ? {
                      url: URL.createObjectURL(picture.thumb),
                      savedAt: picture.savedAt,
                    }
                  : null,
                lastUsed: Math.max(rom.addedAt, picture?.savedAt ?? 0),
              };
            })
            .sort((a, b) => b.lastUsed - a.lastUsed),
        );
      })
      .catch(report);
  }, [report]);

  useEffect(refresh, [refresh]);

  // A ROM stored before its header was read gets it now, once. The bytes are
  // read here, one ROM at a time, and not when the library lists.
  useEffect(() => {
    for (const { rom } of entries ?? []) {
      if (rom.cartridge !== undefined || inspected.current.has(rom.id)) {
        continue;
      }
      inspected.current.add(rom.id);
      void loadRom(rom.id)
        .then(async (stored) => {
          if (stored) {
            await setCartridge(
              rom.id,
              await readCartridge(new Uint8Array(stored.bytes)),
            );
          }
        })
        .then(refresh)
        .catch((cause: unknown) => console.warn("header not read:", cause));
    }
  }, [entries, refresh]);

  // The picture URLs belong to the list they were made for: release them when
  // the list is replaced, and when the library closes.
  useEffect(
    () => () => {
      for (const entry of entries ?? []) {
        if (entry.picture) {
          URL.revokeObjectURL(entry.picture.url);
        }
      }
    },
    [entries],
  );

  const remove = useCallback(
    (id: string) => {
      deleteRom(id).then(refresh).catch(report);
    },
    [refresh, report],
  );

  return { entries, remove };
}
