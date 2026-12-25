/**
 * The menu over a paused game: what to do with the game, and how the picture is
 * drawn.
 */
import { useState, type ReactNode } from "react";
import { BLEND_MODES } from "../emulator/blend";
import type { GameSession, SessionState } from "../GameSession";
import { formatSavedAt, gameName } from "./format";
import { Sheet } from "./Sheet";
import { useFullscreen } from "./useFullscreen";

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
  session,
  state,
  fileName,
}: {
  session: GameSession;
  state: SessionState;
  fileName: string;
}) {
  const { autoSavedAt, picture, pads } = state;
  const fullscreen = useFullscreen();
  // Reset replaces the automatic save, so it takes a second tap.
  const [confirmReset, setConfirmReset] = useState(false);
  return (
    <Sheet
      title={gameName(fileName)}
      className="pause"
      onClose={session.resume}
    >
      <p className="status">Paused{pads > 0 && " · controller connected"}</p>
      <div className="menu-list">
        <button className="btn-primary" onClick={session.resume}>
          Resume
        </button>
        {autoSavedAt !== null && (
          <button
            className="btn-row"
            onClick={() => void session.loadAutoSave()}
          >
            Load auto save · {formatSavedAt(autoSavedAt)}
          </button>
        )}
        <button
          className={confirmReset ? "btn-row btn-danger" : "btn-row"}
          onClick={() =>
            confirmReset ? void session.reset() : setConfirmReset(true)
          }
        >
          {confirmReset ? "Reset and lose the auto save?" : "Reset"}
        </button>
        <button className="btn-row" onClick={() => void session.quit()}>
          Save and quit
        </button>
      </div>
      <div className="settings">
        <Setting label="Frame blend" onClick={session.cycleBlend}>
          {BLEND_MODES[picture.blend]?.label}
        </Setting>
        <Setting label="Pixel grid" onClick={session.toggleGrid}>
          {picture.grid ? "on" : "off"}
        </Setting>
        <Setting label="Color correction" onClick={session.toggleColor}>
          {picture.color ? "on" : "off"}
        </Setting>
        {fullscreen.supported && (
          <Setting label="Fullscreen" onClick={fullscreen.toggle}>
            {fullscreen.active ? "on" : "off"}
          </Setting>
        )}
      </div>
    </Sheet>
  );
}
