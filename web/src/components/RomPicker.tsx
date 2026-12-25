/**
 * The library: the page shown when no game is running. It lists the ROMs stored
 * in this browser, each with its cartridge details and the picture of its
 * automatic save, and starts them. Tapping a row plays it; swiping a row to the
 * left reveals Delete, which still asks before it removes anything. Files are
 * added with the Add button, or by dropping them anywhere on the page.
 *
 * Archives are unpacked on import (see `zip.ts`), and the library holds the bare
 * ROM. Its battery save is keyed by a hash of those bytes, so the same save is
 * found whether the game arrives as a `.gb` or inside a `.zip`, and playing a
 * stored ROM never needs the Compression Streams API.
 */
import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { readCartridge, type CartridgeInfo } from "../emulator/cartridge";
import {
  deleteRom,
  listPictures,
  listRoms,
  loadRom,
  saveRom,
  setCartridge,
  type StoredRom,
} from "../emulator/storage";
import { canInflateZips, readRomFromFile } from "../emulator/zip";
import { formatSavedAt, formatSize, gameName } from "./format";
import { BatteryIcon, ClockIcon, InfoIcon, VibrateIcon } from "./icons";
import { Sheet } from "./Sheet";
import { SwipeRow } from "./SwipeRow";

interface RomPickerProps {
  /**
   * Called synchronously from the tap that opens the file picker or plays a
   * stored ROM, so audio can start inside the gesture (see `App.tsx`).
   */
  onGesture: () => void;
  onRom: (name: string, bytes: Uint8Array) => void;
  onError: (message: string) => void;
}

/** A ROM as the library shows it. */
interface Entry {
  readonly rom: StoredRom;
  /** The automatic save's picture, as an object URL, or null without a save. */
  readonly picture: { readonly url: string; readonly savedAt: number } | null;
  /** When the ROM was last used: the later of its import and its last save. */
  readonly lastUsed: number;
}

function colorLabel(color: CartridgeInfo["color"]): string {
  switch (color) {
    case "dmg":
      return "DMG";
    case "cgb":
      return "GBC";
    case "cgb-only":
      return "GBC only";
  }
}

/** The cartridge's specs in one line, such as "GBC only · MBC3 · 2 MB · 32 KB RAM". */
function specs(rom: StoredRom): string {
  const cart = rom.cartridge;
  if (!cart) {
    return formatSize(rom.size);
  }
  const parts = [colorLabel(cart.color)];
  // A cartridge without a memory controller reports "ROM", which says nothing
  // beside its size.
  if (cart.mapper !== "ROM") {
    parts.push(cart.mapper);
  }
  parts.push(formatSize(cart.romBytes));
  if (cart.ramBytes > 0) {
    parts.push(`${formatSize(cart.ramBytes)} RAM`);
  }
  return parts.join(" · ");
}

/**
 * The same specs as pills, for a wide screen. A spec the cartridge does not have
 * is dimmed, so the pills keep their places in every row.
 */
function SpecPills({ rom }: { rom: StoredRom }) {
  const cart = rom.cartridge;
  return (
    <span className="rom-pills">
      {cart ? (
        <>
          <span className="rom-pill">{cart.mapper}</span>
          <span className="rom-pill">{colorLabel(cart.color)}</span>
          <span className="rom-pill">ROM {formatSize(cart.romBytes)}</span>
          {cart.ramBytes > 0 ? (
            <span className="rom-pill">RAM {formatSize(cart.ramBytes)}</span>
          ) : (
            <span className="rom-pill off">No RAM</span>
          )}
        </>
      ) : (
        <span className="rom-pill">ROM {formatSize(rom.size)}</span>
      )}
    </span>
  );
}

/**
 * One of the cartridge's features, in a fixed slot. A feature the cartridge has
 * is bright; one it does not have is dimmed, so the slots line up across rows.
 */
function Feature({
  on,
  label,
  icon,
}: {
  on: boolean;
  label: string;
  icon: ReactNode;
}) {
  return (
    <span
      className={on ? "rom-feature on" : "rom-feature"}
      role="img"
      title={label}
      aria-label={`${label}: ${on ? "yes" : "no"}`}
    >
      {icon}
    </span>
  );
}

/**
 * One ROM's row: its picture, then its name, its last save and its cartridge, and
 * the cartridge's features down the right side.
 */
function RomRow({
  rom,
  picture,
}: {
  rom: StoredRom;
  picture: Entry["picture"];
}) {
  return (
    <div className="rom">
      {picture ? (
        <img className="rom-thumb" src={picture.url} alt="" />
      ) : (
        <span className="rom-thumb empty" aria-hidden="true" />
      )}
      <span className="rom-text">
        <span className="name" title={rom.name}>
          {gameName(rom.name)}
        </span>
        <span className="meta">
          {picture ? `Saved ${formatSavedAt(picture.savedAt)}` : "No save yet"}
        </span>
        <span className="meta specs">{specs(rom)}</span>
      </span>
      <SpecPills rom={rom} />
      <span className="rom-features">
        <Feature
          on={rom.cartridge?.battery ?? false}
          label="Battery save"
          icon={<BatteryIcon />}
        />
        <Feature
          on={rom.cartridge?.rtc ?? false}
          label="Real-time clock"
          icon={<ClockIcon />}
        />
        <Feature
          on={rom.cartridge?.rumble ?? false}
          label="Rumble"
          icon={<VibrateIcon />}
        />
      </span>
    </div>
  );
}

export function RomPicker({ onGesture, onRom, onError }: RomPickerProps) {
  // Null until the first read is done, so a full library never shows as empty.
  const [entries, setEntries] = useState<readonly Entry[] | null>(null);
  const [dragging, setDragging] = useState(false);
  const [busy, setBusy] = useState(false);
  // The row whose Delete action is showing, after a swipe, if any.
  const [revealed, setRevealed] = useState<string | null>(null);
  // The ROM whose Delete is waiting for confirmation, if any.
  const [confirming, setConfirming] = useState<string | null>(null);
  const [showInfo, setShowInfo] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);
  // ROMs whose header has been read this session, so each is read once.
  const inspected = useRef(new Set<string>());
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
          <h1 className="brand">spelpojk</h1>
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

        {entries?.length === 0 && (
          <div className="empty">
            <h2>No games yet</h2>
            <p>
              Add a .gb, .gbc or .zip file, or drop one here. It stays on this
              device.
            </p>
          </div>
        )}
        {entries !== null && entries.length > 0 && (
          <ul className="rom-list">
            {entries.map(({ rom, picture }) => (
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
                  <RomRow rom={rom} picture={picture} />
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

      {showInfo && (
        <Sheet title="About spelpojk" onClose={() => setShowInfo(false)}>
          <p>
            Add a <code>.gb</code> or <code>.gbc</code> ROM, or a{" "}
            <code>.zip</code> containing one.
          </p>
          <p>
            Your game is saved every 30 seconds, and when you leave it. Nothing
            leaves your device: ROMs and saves are kept in this browser&apos;s
            IndexedDB.
          </p>
          <p>
            To delete a game, swipe it to the left, or press Delete while it is
            focused.
          </p>
          <p>Icons on a game show what its cartridge has:</p>
          <ul className="legend">
            <li>
              <BatteryIcon /> Battery save
            </li>
            <li>
              <ClockIcon /> Real-time clock
            </li>
            <li>
              <VibrateIcon /> Rumble
            </li>
          </ul>
          {!canInflate && (
            <p className="note">
              This browser cannot unzip <code>.zip</code> files: the Compression
              Streams API is missing. Extract the ROM first.
            </p>
          )}
          <div className="menu-list">
            <button className="btn-row" onClick={() => setShowInfo(false)}>
              Close
            </button>
          </div>
        </Sheet>
      )}
    </div>
  );
}
