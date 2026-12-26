/**
 * The menu over a paused game: leaving it either way, then the settings, and last
 * the two actions that lose progress, away from the ones used every time.
 */
import { useState } from "react";
import { BLEND_MODES } from "../emulator/blend";
import type { GameSession, SessionState } from "../GameSession";
import { formatSavedAt, gameName } from "./format";
import { Sheet } from "./Sheet";
import { SwitchSetting } from "./Switch";
import { useFullscreen } from "./useFullscreen";

export function PauseSheet({
  session,
  state,
  fileName,
  debugOpen,
  onToggleDebug,
}: {
  session: GameSession;
  state: SessionState;
  fileName: string;
  debugOpen: boolean;
  onToggleDebug: () => void;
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
        <button className="btn-row" onClick={() => void session.quit()}>
          Save and quit
        </button>
      </div>
      <div className="pause-settings">
        <h3>Picture</h3>
        <div className="settings">
          <button className="setting" onClick={session.cycleBlend}>
            <span>Frame blend</span>
            <span className="setting-value">
              {BLEND_MODES[picture.blend]?.label}
            </span>
          </button>
          <SwitchSetting
            label="Pixel grid"
            on={picture.grid}
            onToggle={session.toggleGrid}
          />
          <SwitchSetting
            label="Color correction"
            on={picture.color}
            onToggle={session.toggleColor}
          />
        </div>
        <h3>View</h3>
        <div className="settings">
          {fullscreen.supported && (
            <SwitchSetting
              label="Fullscreen"
              on={fullscreen.active}
              onToggle={fullscreen.toggle}
            />
          )}
          <SwitchSetting
            label="Debug view"
            on={debugOpen}
            onToggle={onToggleDebug}
          />
        </div>
      </div>
      <div className="pause-back">
        <h3>Go back</h3>
        <div className="pause-back-row">
          {autoSavedAt !== null && (
            <button
              className="btn-row"
              onClick={() => void session.loadAutoSave()}
            >
              Load auto save
              <span className="btn-detail">{formatSavedAt(autoSavedAt)}</span>
            </button>
          )}
          <button
            className="btn-row btn-danger"
            onClick={() =>
              confirmReset ? void session.reset() : setConfirmReset(true)
            }
          >
            {confirmReset ? "Really reset?" : "Reset"}
            <span className="btn-detail">
              {confirmReset
                ? autoSavedAt === null
                  ? "Tap again to restart"
                  : "Loses the auto save"
                : "Restart the game"}
            </span>
          </button>
        </div>
      </div>
    </Sheet>
  );
}
