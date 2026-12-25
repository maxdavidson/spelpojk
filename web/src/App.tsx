/**
 * The application shell: which of the screens shows. The game itself, and
 * everything that must not wait on a render, is in GameSession. The core runs in a
 * worker, so a busy render cannot stall the game.
 */
import { useState } from "react";
import { DebugPanel } from "./components/DebugPanel";
import { GameBar } from "./components/GameBar";
import { LabSheet } from "./components/LabSheet";
import { PauseSheet } from "./components/PauseSheet";
import { RomPicker } from "./components/RomPicker";
import { Screen } from "./components/Screen";
import { Sheet } from "./components/Sheet";
import { TouchControls } from "./components/TouchControls";
import { useGameSession } from "./useGameSession";
import { useShortcuts } from "./useShortcuts";

export function App() {
  const { session, state } = useGameSession();
  useShortcuts(session);
  const [debugOpen, setDebugOpen] = useState(false);
  // The audio lab, opened from the debug view.
  const [labOpen, setLabOpen] = useState(false);
  const { phase, title, error } = state;

  return (
    <main className="app">
      {/* The picture's own box, so the in-game logo can anchor to its corner. */}
      <div className="stage">
        <Screen key={state.canvasKey} onCanvas={session.setCanvas} />
        {phase !== "library" && (
          <img
            className="stage-logo"
            src="./favicon.svg"
            alt=""
            aria-hidden="true"
          />
        )}
      </div>
      {phase === "library" ? (
        <RomPicker
          onGesture={session.unlockAudio}
          onRom={(name, bytes) => void session.open(name, bytes)}
          onError={session.showError}
        />
      ) : (
        <>
          <GameBar
            session={session}
            state={state}
            debugOpen={debugOpen}
            onToggleDebug={() => setDebugOpen((open) => !open)}
          />
          <TouchControls input={session.input} />
          {debugOpen && (
            <DebugPanel
              speed={state.speed}
              onCycleSpeed={session.cycleSpeed}
              framesPerSecond={session.framesPerSecond}
              deviceTiming={session.deviceTiming}
              onOpenLab={() => setLabOpen(true)}
            />
          )}
          {labOpen && (
            <LabSheet
              api={session.lab}
              route={state.audioRing ? "shared ring" : "port or page"}
              sound={!state.muted}
              speed={state.speed}
              onClose={() => setLabOpen(false)}
            />
          )}
        </>
      )}
      {phase === "paused" && title !== null && (
        <PauseSheet session={session} state={state} fileName={title} />
      )}
      {error !== null && (
        <Sheet title="Something went wrong" onClose={session.dismissError}>
          <p className="error">{error}</p>
          <div className="menu-list">
            <button className="btn-row" onClick={session.dismissError}>
              Dismiss
            </button>
          </div>
        </Sheet>
      )}
    </main>
  );
}
