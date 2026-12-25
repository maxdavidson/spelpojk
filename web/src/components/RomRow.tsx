import type { ReactNode } from "react";
import type { CartridgeInfo } from "../emulator/cartridge";
import type { StoredRom } from "../emulator/storage";
import { formatSavedAt, formatSize, gameName } from "./format";
import { BatteryIcon, ClockIcon, VibrateIcon } from "./icons";
import type { Entry } from "./useLibrary";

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
export function RomRow({ rom, picture }: Pick<Entry, "rom" | "picture">) {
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
