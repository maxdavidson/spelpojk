import type { GameSession, SessionState } from "../GameSession";
import { DebugIcon, MenuIcon, SpeakerIcon } from "./icons";
import { SpeedButton } from "./SpeedButton";

/** The bar over the game: the menu, then the messages, the speed and the sound. */
export function GameBar({
  session,
  state,
  debugOpen,
  onToggleDebug,
}: {
  session: GameSession;
  state: SessionState;
  debugOpen: boolean;
  onToggleDebug: () => void;
}) {
  const { muted, speed, notice, audioState } = state;
  const running = state.phase === "running";
  // Sound plays only at 1x: away from it the icon shows sound as off, without
  // changing the mute setting.
  const soundPaused = speed !== 1;
  const offForSpeed = soundPaused && !muted;
  return (
    <header className="bar">
      <img className="bar-logo" src="./favicon.svg" alt="" aria-hidden="true" />
      <button
        className="icon-button menu-button"
        aria-label="Menu"
        aria-haspopup="dialog"
        onClick={session.pause}
      >
        <MenuIcon />
      </button>
      <div className="bar-status">
        {running && notice && (
          <button className="chip" onClick={session.dismissNotice}>
            {notice}
          </button>
        )}
        {running && audioState !== "running" && (
          <button className="chip" onClick={session.unlockAudio}>
            Tap for sound
          </button>
        )}
        {running && (
          <SpeedButton
            speed={speed}
            framesPerSecond={session.framesPerSecond}
            onCycle={session.cycleSpeed}
          />
        )}
        <button
          className={offForSpeed ? "icon-button implicit-off" : "icon-button"}
          disabled={soundPaused}
          aria-label={muted ? "Unmute" : "Mute"}
          title={offForSpeed ? "Sound is off at this speed" : undefined}
          onClick={session.toggleMute}
        >
          <SpeakerIcon muted={muted || soundPaused} />
        </button>
        {running && (
          <button
            className={debugOpen ? "icon-button active" : "icon-button"}
            aria-label={
              debugOpen ? "Close the debug view" : "Open the debug view"
            }
            aria-pressed={debugOpen}
            onClick={onToggleDebug}
          >
            <DebugIcon />
          </button>
        )}
      </div>
    </header>
  );
}
