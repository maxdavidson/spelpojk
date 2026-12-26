import type { GameSession, SessionState } from "../GameSession";
import { MenuIcon, SpeakerIcon } from "./icons";
import { SpeedButton } from "./SpeedButton";

/**
 * The bar over the game: two capsules, one in each corner. The mark opens the menu
 * on the left; the speed and the sound share the right, after any message.
 */
export function GameBar({
  session,
  state,
}: {
  session: GameSession;
  state: SessionState;
}) {
  const { muted, speed, notice, audioState } = state;
  const running = state.phase === "running";
  // Sound plays only at 1x: away from it the icon shows sound as off, without
  // changing the mute setting.
  const soundPaused = speed !== 1;
  const offForSpeed = soundPaused && !muted;
  return (
    <header className="bar">
      <button
        className="capsule menu-button"
        aria-label="Menu"
        aria-haspopup="dialog"
        onClick={session.pause}
      >
        <img src="./favicon.svg" alt="" />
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
        <div className="capsule">
          {running && (
            <SpeedButton
              speed={speed}
              framesPerSecond={session.framesPerSecond}
              onCycle={session.cycleSpeed}
            />
          )}
          <button
            className="capsule-button sound-button"
            disabled={soundPaused}
            aria-label={muted ? "Unmute" : "Mute"}
            title={offForSpeed ? "Sound is off at this speed" : undefined}
            onClick={session.toggleMute}
          >
            <SpeakerIcon muted={muted || soundPaused} />
          </button>
        </div>
      </div>
    </header>
  );
}
