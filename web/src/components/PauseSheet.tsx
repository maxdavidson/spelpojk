/**
 * The menu over a paused game: what to do with the game, and how the picture is
 * drawn.
 */
import { useState, type ReactNode } from "react";
import { BLEND_MODES } from "../emulator/blend";
import type { PictureSettings } from "../settings";
import { formatSavedAt, gameName } from "./format";
import { Sheet } from "./Sheet";

/** One setting: its name on the left, its value on the right. */
function Setting({
  label,
  onClick,
  children,
}: {
  label: string;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <button className="setting" onClick={onClick}>
      <span>{label}</span>
      <span className="setting-value">{children}</span>
    </button>
  );
}

export function PauseSheet({
  fileName,
  controllerConnected,
  autoSavedAt,
  picture,
  fullscreen,
  onResume,
  onLoad,
  onReset,
  onQuit,
  onCycleBlend,
  onToggleGrid,
  onToggleColor,
}: {
  fileName: string;
  controllerConnected: boolean;
  /** When the automatic save was made, or null without one. */
  autoSavedAt: number | null;
  picture: PictureSettings;
  /** Null where the browser has no fullscreen, such as an iPhone. */
  fullscreen: { active: boolean; toggle: () => void } | null;
  onResume: () => void;
  onLoad: () => void;
  onReset: () => void;
  onQuit: () => void;
  onCycleBlend: () => void;
  onToggleGrid: () => void;
  onToggleColor: () => void;
}) {
  // Reset replaces the automatic save, so it takes a second tap.
  const [confirmReset, setConfirmReset] = useState(false);
  return (
    <Sheet title={gameName(fileName)} className="pause" onClose={onResume}>
      <p className="status">
        Paused{controllerConnected && " · controller connected"}
      </p>
      <div className="menu-list">
        <button className="btn-primary" onClick={onResume}>
          Resume
        </button>
        {autoSavedAt !== null && (
          <button className="btn-row" onClick={onLoad}>
            Load auto save · {formatSavedAt(autoSavedAt)}
          </button>
        )}
        <button
          className={confirmReset ? "btn-row btn-danger" : "btn-row"}
          onClick={confirmReset ? onReset : () => setConfirmReset(true)}
        >
          {confirmReset ? "Reset and lose the auto save?" : "Reset"}
        </button>
        <button className="btn-row" onClick={onQuit}>
          Save and quit
        </button>
      </div>
      <div className="settings">
        <Setting label="Frame blend" onClick={onCycleBlend}>
          {BLEND_MODES[picture.blend]?.label}
        </Setting>
        <Setting label="Pixel grid" onClick={onToggleGrid}>
          {picture.grid ? "on" : "off"}
        </Setting>
        <Setting label="Color correction" onClick={onToggleColor}>
          {picture.color ? "on" : "off"}
        </Setting>
        {fullscreen && (
          <Setting label="Fullscreen" onClick={fullscreen.toggle}>
            {fullscreen.active ? "on" : "off"}
          </Setting>
        )}
      </div>
    </Sheet>
  );
}
