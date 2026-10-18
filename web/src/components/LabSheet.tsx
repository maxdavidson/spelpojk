/**
 * The audio lab: runs the timed trials in `emulator/lab.ts` and shows the report
 * to copy. It is opened from the debug view, on the phone or the desktop.
 */
import { useRef, useState } from "react";
import {
  buildReport,
  LAB_DEFAULT_TARGET,
  LAB_DEFAULT_TIMER_MS,
  LAB_TRIALS,
  runTrial,
  type LabApi,
  type TrialResult,
} from "../emulator/lab";
import { speedFactor, type Speed } from "../emulator/pacingModes";

/** How long each trial measures, in seconds. */
const DURATIONS = [10, 20, 30, 60];

export function LabSheet({
  api,
  route,
  sound,
  speed,
  onClose,
}: {
  readonly api: LabApi;
  /** How the audio reaches the worker, for the report. */
  readonly route: string;
  /** The sound and speed to restore when the lab is done. */
  readonly sound: boolean;
  readonly speed: Speed;
  readonly onClose: () => void;
}) {
  const [running, setRunning] = useState(false);
  const [lowPower, setLowPower] = useState(false);
  // Safari's unlocked rAF experimental feature; the page cannot tell, so it is recorded.
  const [unlocked, setUnlocked] = useState(false);
  const [seconds, setSeconds] = useState(20);
  const [status, setStatus] = useState("");
  const [report, setReport] = useState("");
  // Results accumulate across runs until cleared, so single trials can be added up.
  const results = useRef<TrialResult[]>([]);
  const stopped = useRef(false);
  const reportText = useRef<HTMLTextAreaElement>(null);

  async function run(indices: readonly number[]): Promise<void> {
    if (api.stats() === null) {
      setStatus("Start a game first, then open the lab.");
      return;
    }
    setRunning(true);
    stopped.current = false;
    for (const index of indices) {
      const trial = LAB_TRIALS[index];
      if (trial === undefined) {
        continue;
      }
      setStatus(`Running ${index + 1} of ${LAB_TRIALS.length}: ${trial.name}`);
      try {
        const result = await runTrial(
          trial,
          seconds,
          api,
          () => stopped.current,
          { lowPowerMode: lowPower, unlockedRaf: unlocked },
        );
        if (result === null) {
          break;
        }
        results.current = [...results.current, result];
        setReport(
          buildReport(results.current, {
            route,
            seconds,
          }),
        );
      } catch (cause) {
        setStatus(cause instanceof Error ? cause.message : String(cause));
        break;
      }
    }
    // Put the game back as it was before the lab.
    api.setClock(sound, speedFactor(speed));
    api.setTuning(LAB_DEFAULT_TARGET, LAB_DEFAULT_TIMER_MS);
    api.setPresenter("page");
    setStatus(stopped.current ? "Stopped." : "Done. Copy the report below.");
    setRunning(false);
  }

  async function copy(): Promise<void> {
    try {
      await navigator.clipboard.writeText(report);
      setStatus("Copied.");
    } catch {
      reportText.current?.select();
      setStatus("Select the report and copy it.");
    }
  }

  // While a trial runs, the lab is a strip along the bottom, so the game shows behind it.
  if (running) {
    return (
      <div className="overlay lab-running">
        <div className="lab-bar">
          <p className="status">{status}</p>
          <button className="btn-row" onClick={() => (stopped.current = true)}>
            Stop
          </button>
        </div>
      </div>
    );
  }

  return (
    <div className="overlay">
      <div className="sheet lab">
        <h2>Audio lab</h2>
        <p className="note">
          Route: {route}. Each trial waits 3 s, then measures for {seconds} s.
          Keep the game running and the screen on.
        </p>
        <div className="menu-list">
          <button
            className="btn-row"
            disabled={running}
            onClick={() => setLowPower((on) => !on)}
          >
            Low Power Mode: {lowPower ? "on" : "off"}
          </button>
          <button
            className="btn-row"
            disabled={running}
            onClick={() => setUnlocked((on) => !on)}
          >
            Unlocked rAF (Safari experimental): {unlocked ? "on" : "off"}
          </button>
          <div className="lab-durations">
            {DURATIONS.map((d) => (
              <button
                key={d}
                className={d === seconds ? "btn-primary" : "btn-row"}
                disabled={running}
                onClick={() => setSeconds(d)}
              >
                {d} s
              </button>
            ))}
          </div>
          <button
            className="btn-primary"
            disabled={running}
            onClick={() => void run(LAB_TRIALS.map((_, i) => i))}
          >
            Run all {LAB_TRIALS.length} trials
          </button>
          {LAB_TRIALS.map((trial, i) => (
            <button
              key={trial.name}
              className="btn-row"
              disabled={running}
              onClick={() => void run([i])}
            >
              {trial.name}
            </button>
          ))}
          {running && (
            <button
              className="btn-row"
              onClick={() => (stopped.current = true)}
            >
              Stop
            </button>
          )}
          <button
            className="btn-row"
            disabled={running}
            onClick={() => {
              results.current = [];
              setReport("");
              setStatus("Cleared.");
            }}
          >
            Clear results
          </button>
          <button className="btn-row" disabled={running} onClick={onClose}>
            Close
          </button>
        </div>
        <p className="status">{status}</p>
        {report !== "" && (
          <>
            <textarea
              ref={reportText}
              className="lab-report"
              readOnly
              value={report}
              onFocus={(event) => event.currentTarget.select()}
            />
            <button className="btn-primary" onClick={() => void copy()}>
              Copy report
            </button>
          </>
        )}
      </div>
    </div>
  );
}
