import { useState } from "react";
import { canInflateZips } from "../emulator/zip";
import { BatteryIcon, ClockIcon, VibrateIcon } from "./icons";
import { Sheet } from "./Sheet";
import { checkForUpdate, type UpdateStatus } from "../update";
import { updateNow, useUpdateStatus } from "./useUpdate";

/** What the update button says. */
const UPDATE_LABELS: Record<Exclude<UpdateStatus, "off">, string> = {
  idle: "Check for updates",
  updated: "Check for updates",
  checking: "Checking…",
  current: "You have the latest version",
  failed: "Could not update. Try again",
  downloading: "Downloading the update…",
  ready: "Update now",
  updating: "Updating…",
};

/** What the player does with a file and a save, and what the library's icons mean. */
export function AboutSheet({ onClose }: { onClose: () => void }) {
  // Read once on mount: whether this browser can inflate a zip does not change
  // while the page is open.
  const [canInflate] = useState(canInflateZips);
  const update = useUpdateStatus();
  return (
    <Sheet title="About spelpojk" onClose={onClose}>
      <p>
        Add a <code>.gb</code> or <code>.gbc</code> ROM, or a <code>.zip</code>{" "}
        containing one.
      </p>
      <p>
        Your game is saved every 30 seconds, and when you leave it. Nothing
        leaves your device: ROMs and saves are kept in this browser&apos;s
        IndexedDB. Clearing the browser&apos;s data deletes them.
      </p>
      <p>
        Press and hold a game, or right-click it, to export its save to a file,
        import one, or delete the game.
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
        {update !== "off" && (
          <button
            className={update === "ready" ? "btn-primary" : "btn-row"}
            disabled={["checking", "downloading", "updating"].includes(update)}
            onClick={() =>
              update === "ready" ? updateNow() : void checkForUpdate()
            }
          >
            {UPDATE_LABELS[update]}
          </button>
        )}
        <button className="btn-row" onClick={onClose}>
          Close
        </button>
      </div>
      <p className="note sheet-foot">Version {__VERSION__}</p>
    </Sheet>
  );
}
