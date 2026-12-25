/**
 * The debug view: the frame pacing, the audio clock and the audio ring, live.
 * It sits over the top of the picture: the controls, then the numbers beside the
 * charts.
 */
import {
  useEffect,
  useState,
  useSyncExternalStore,
  type ReactNode,
} from "react";
import { RING_FRAMES } from "../audio/constants";
import type { DeviceTiming } from "../emulator/audio";
import type { DebugStats } from "../emulator/debugStats";
import {
  getSnapshot,
  subscribeStats,
  type StoreSnapshot,
} from "../emulator/debugStore";
import {
  lockLabel,
  speedFactor,
  speedLabel,
  type Speed,
} from "../emulator/pacingModes";
import type { Sample } from "../emulator/timeseries";
import { usePolled } from "./usePolled";

/** The span of time the charts show, in milliseconds. */
const CHART_MS = 20000;
const CHART_WIDTH = 300;
const CHART_HEIGHT = 36;

/** One value: a small label beside it. */
function Cell({
  label,
  children,
}: {
  readonly label: string;
  readonly children: ReactNode;
}) {
  return (
    <div className="debug-row">
      <span className="debug-label">{label}</span>
      <span>{children}</span>
    </div>
  );
}

/** A control in the controls row: a label beside its button. */
function Control({ label, children }: { label: string; children: ReactNode }) {
  return (
    <span className="debug-control">
      <span className="debug-label">{label}</span>
      {children}
    </span>
  );
}

/**
 * The page's own animation-frame rate, measured on the main thread, to set
 * against the worker's: if the two vary together, the display is the cause.
 */
function usePageRefresh(): number {
  const [hz, setHz] = useState(0);
  useEffect(() => {
    const samples: number[] = [];
    let last = 0;
    let sinceUpdate = 0;
    let frame = 0;
    let alive = true;
    const loop = (time: number) => {
      if (!alive) {
        return;
      }
      if (last > 0 && time > last) {
        samples.push(time - last);
        sinceUpdate += 1;
        if (samples.length > 60) {
          samples.shift();
        }
      }
      last = time;
      // A few times a second: each update sorts the samples and re-renders.
      if (samples.length >= 60 && sinceUpdate >= 15) {
        sinceUpdate = 0;
        const sorted = [...samples].sort((a, b) => a - b);
        setHz(1000 / (sorted[30] ?? 16.7));
      }
      frame = requestAnimationFrame(loop);
    };
    frame = requestAnimationFrame(loop);
    return () => {
      alive = false;
      cancelAnimationFrame(frame);
    };
  }, []);
  return hz;
}

/**
 * Values against time: the newest at the right, the last 20 s shown. `floor` is
 * the least the scale reaches, and `reference` is a normal value, drawn dashed.
 */
function TimeChart({
  label,
  points,
  floor,
  reference,
}: {
  readonly label: string;
  readonly points: readonly Sample[];
  readonly floor: number;
  readonly reference: number;
}) {
  const newest = points.at(-1)?.t ?? 0;
  const shown = points.filter((point) => newest - point.t <= CHART_MS);
  const last = shown.at(-1)?.v;
  const peak = shown.reduce((high, point) => Math.max(high, point.v), 0);
  const scale = Math.max(floor, peak * 1.1);
  const y = (value: number) =>
    CHART_HEIGHT - (Math.min(value, scale) / scale) * CHART_HEIGHT;
  const line = shown
    .map((point) => {
      const x = ((CHART_MS - (newest - point.t)) / CHART_MS) * CHART_WIDTH;
      return `${x.toFixed(1)},${y(point.v).toFixed(1)}`;
    })
    .join(" ");
  return (
    <div className="debug-chart">
      <div className="debug-chart-head">
        <span className="debug-label">{label}</span>
        <span>
          {last === undefined ? "—" : last.toFixed(1)} · max {peak.toFixed(1)}
        </span>
      </div>
      <svg
        className="debug-chart-svg"
        viewBox={`0 0 ${CHART_WIDTH} ${CHART_HEIGHT}`}
        preserveAspectRatio="none"
      >
        <line
          className="debug-chart-ref"
          x1="0"
          x2={CHART_WIDTH}
          y1={y(reference)}
          y2={y(reference)}
        />
        <polyline points={line} />
      </svg>
    </div>
  );
}

/** The numbers, one to a row. */
function StatusCells({
  s,
  speed,
  framesPerSecond,
  device,
}: {
  readonly s: DebugStats;
  readonly speed: Speed;
  readonly framesPerSecond: number;
  readonly device: DeviceTiming;
}) {
  const pageHz = usePageRefresh();
  return (
    <>
      <Cell label="lock">
        {lockLabel(s.ticksPerFrame, speed, framesPerSecond)}
      </Cell>
      <Cell label="frames">
        {framesPerSecond.toFixed(1)}/s
        {speed === "max" && ` · busy ${Math.round(s.busy * 100)}%`}
      </Cell>
      <Cell label="refresh">
        worker {s.refreshHz > 0 ? s.refreshHz.toFixed(1) : "—"} · page{" "}
        {pageHz > 0 ? pageHz.toFixed(1) : "—"} Hz
      </Cell>
      <Cell label="presenter">
        {s.presenter === "worker" ? "worker" : "page"}
      </Cell>
      <Cell label="tick">{s.tickMs.toFixed(2)} ms</Cell>
      <Cell label="delivery">
        {s.deliveryMs.toFixed(2)} ms · worst {s.deliveryMaxMs.toFixed(2)} ms
      </Cell>
      <Cell label="clock">{Math.round(s.clockHz)} Hz</Cell>
      <Cell label="ring">
        {s.fill} of {RING_FRAMES} · {s.fillMin}–{s.fillMax} · target {s.target}
      </Cell>
      <Cell label="audio">
        underruns {s.underrunBlocks} · silent {s.silentFrames} · dropped{" "}
        {s.overflowFrames}
      </Cell>
      <Cell label="output">
        {s.sampleRate} Hz · {s.stalled ? "stalled" : "flowing"}
      </Cell>
      <Cell label="device">
        {device.latencyMs != null ? device.latencyMs.toFixed(1) : "—"} ms ·{" "}
        {device.driftPpm != null
          ? `${device.driftPpm >= 0 ? "+" : ""}${device.driftPpm.toFixed(0)}`
          : "—"}{" "}
        ppm
      </Cell>
    </>
  );
}

/** The charts: the picture and the audio over time, one under another. */
function ChartsColumn({
  s,
  speed,
  history,
}: {
  readonly s: DebugStats;
  readonly speed: Speed;
  readonly history: StoreSnapshot["history"];
}) {
  return (
    <div className="debug-charts">
      <TimeChart
        label="frames/picture"
        points={history.step}
        floor={3}
        reference={s.ticksPerFrame === 0.5 ? 2 : 1}
      />
      <TimeChart
        label="presented"
        points={history.present}
        floor={20}
        reference={16.7}
      />
      <TimeChart
        label="actual speed"
        points={history.speed}
        floor={1}
        reference={speedFactor(speed) === Infinity ? 0 : speedFactor(speed)}
      />
      <TimeChart
        label="audio timer"
        points={history.audioTimer}
        floor={8}
        reference={4}
      />
      <TimeChart
        label="ring fill"
        points={history.fill}
        floor={1024}
        reference={s.target}
      />
    </div>
  );
}

export function DebugPanel({
  speed,
  onCycleSpeed,
  framesPerSecond,
  deviceTiming,
  onOpenLab,
}: {
  readonly speed: Speed;
  readonly onCycleSpeed: () => void;
  readonly framesPerSecond: () => number;
  readonly deviceTiming: () => DeviceTiming;
  readonly onOpenLab: () => void;
}) {
  // The store hands over a new snapshot on every publish, so the charts update.
  const snapshot = useSyncExternalStore(subscribeStats, getSnapshot);
  const stats = snapshot.stats;
  const fps = usePolled(framesPerSecond);
  const device = usePolled(deviceTiming);
  return (
    <div className="debug-panel" aria-label="Debug view">
      <div className="debug-controls">
        <Control label="speed">
          <button className="debug-button" type="button" onClick={onCycleSpeed}>
            {speedLabel(speed)}
          </button>
        </Control>
        <Control label="lab">
          <button className="debug-button" type="button" onClick={onOpenLab}>
            open
          </button>
        </Control>
      </div>
      {stats === null ? (
        "Waiting for the emulator…"
      ) : (
        <div className="debug-body">
          <div className="debug-list">
            <StatusCells
              s={stats}
              speed={speed}
              framesPerSecond={fps}
              device={device}
            />
          </div>
          <ChartsColumn s={stats} speed={speed} history={snapshot.history} />
        </div>
      )}
    </div>
  );
}
