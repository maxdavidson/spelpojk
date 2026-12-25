import { useState } from "react";
import { canInflateZips } from "../emulator/zip";
import { BatteryIcon, ClockIcon, VibrateIcon } from "./icons";
import { Sheet } from "./Sheet";

/** What the player does with a file and a save, and what the library's icons mean. */
export function AboutSheet({ onClose }: { onClose: () => void }) {
  // Read once on mount: whether this browser can inflate a zip does not change
  // while the page is open.
  const [canInflate] = useState(canInflateZips);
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
        The button at the end of a game&apos;s row exports its save to a file,
        imports one, or deletes the game.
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
        <button className="btn-row" onClick={onClose}>
          Close
        </button>
      </div>
    </Sheet>
  );
}
