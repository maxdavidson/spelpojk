/**
 * The debug view: the frame pacing, the audio clock and the audio ring, live.
 * It sits over the top of the picture, and is shown from a tap on the frame rate.
 * Two pages: the status (controls and numbers), and the charts.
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
import { PACING_LABELS, type PacingMode } from "../emulator/pacingModes";
import type { Sample } from "../emulator/timeseries";

const SPARK_WIDTH = 120;
const SPARK_HEIGHT = 26;
/** The span of time the charts show, in milliseconds. */
const CHART_MS = 20000;
const CHART_WIDTH = 300;
const CHART_HEIGHT = 36;

type Page = "status" | "charts";

/** One value in the status grid: a small label above it. */
function Cell({
  label,
  wide,
  children,
}: {
  readonly label: string;
  readonly wide?: boolean;
  readonly children: ReactNode;
}) {
  return (
    <div className={wide ? "debug-cell wide" : "debug-cell"}>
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
    let frame = 0;
    let alive = true;
    const loop = (time: number) => {
      if (!alive) {
        return;
      }
      if (last > 0 && time > last) {
        samples.push(time - last);
        if (samples.length > 60) {
          samples.shift();
        }
      }
      last = time;
      if (samples.length >= 60 && samples.length % 15 === 0) {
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

/** A graph of the recent values, scaled to their own range. */
function Spark({
  label,
  values,
}: {
  readonly label: string;
  readonly values: readonly number[];
}) {
  let points = "";
  if (values.length > 1) {
    const low = Math.min(...values);
    const span = Math.max(...values) - low || 1;
    points = values
      .map((value, i) => {
        const x = (i * SPARK_WIDTH) / (values.length - 1);
        const y =
          SPARK_HEIGHT - 2 - ((value - low) / span) * (SPARK_HEIGHT - 4);
        return `${x.toFixed(1)},${y.toFixed(1)}`;
      })
      .join(" ");
  }
  return (
    <div className="debug-chart">
      <div className="debug-chart-head">
        <span className="debug-label">{label}</span>
      </div>
      <svg
        className="debug-spark"
        viewBox={`0 0 ${SPARK_WIDTH} ${SPARK_HEIGHT}`}
        preserveAspectRatio="none"
      >
        <polyline points={points} />
      </svg>
    </div>
  );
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

/** The numbers on the status page, two to a row. */
function StatusCells({
  s,
  framesPerSecond,
  device,
}: {
  readonly s: DebugStats;
  readonly framesPerSecond: number;
  readonly device: DeviceTiming | null;
}) {
  const pageHz = usePageRefresh();
  const locked = s.ticksPerFrame > 0;
  return (
    <>
      <Cell label="refresh" wide>
        worker{" "}
        {s.driver === "frame" && s.refreshHz > 0
          ? `${s.refreshHz.toFixed(2)} Hz`
          : "—"}{" "}
        · page {pageHz > 0 ? `${pageHz.toFixed(2)} Hz` : "—"}
      </Cell>
      <Cell label="driver">
        {s.driver === "timer" ? "timer (frames slow)" : "page frames"}
      </Cell>
      <Cell label="presenter">
        {s.presenter === "worker" ? "worker" : "page"}
      </Cell>
      <Cell label="lock">
        {locked ? `${s.ticksPerFrame} tick/frame` : "wall clock"}
      </Cell>
      <Cell label="frames">
        {framesPerSecond.toFixed(1)}/s · hold {s.longestHoldTicks} ticks
      </Cell>
      <Cell label="tick">
        {s.tickMs.toFixed(2)} ms · spread {s.tickSpreadMs.toFixed(2)}
      </Cell>
      <Cell label="delivery">
        {s.deliveryMs.toFixed(2)} ms · worst {s.deliveryMaxMs.toFixed(2)} ms
      </Cell>
      <Cell label="clock">
        {Math.round(s.clockHz)} Hz · due {Math.round(s.cyclesPerSecond)}
      </Cell>
      <Cell label="trim">
        {(s.trim * 100).toFixed(3)} % · rate control{" "}
        {s.rateControlOn ? "on" : "off"}
      </Cell>
      <Cell label="ring" wide>
        {s.fill} of {RING_FRAMES} · {s.fillMin}–{s.fillMax} · target {s.target}
      </Cell>
      <Cell label="audio" wide>
        underruns {s.underrunBlocks} · silent {s.silentFrames} · dropped{" "}
        {s.overflowFrames}
      </Cell>
      <Cell label="output">
        {s.sampleRate} Hz · {s.stalled ? "stalled" : "flowing"}
      </Cell>
      <Cell label="tick run">
        owed {s.owed} · ran {s.advanced}
      </Cell>
      <Cell label="device" wide>
        {device?.latencyMs != null ? `${device.latencyMs.toFixed(1)} ms` : "—"}{" "}
        latency · clock{" "}
        {device?.driftPpm != null
          ? `${device.driftPpm >= 0 ? "+" : ""}${device.driftPpm.toFixed(0)} ppm`
          : "—"}
      </Cell>
    </>
  );
}

/** The charts page: the picture and the audio over time, two to a row. */
function ChartsPage({
  s,
  history,
}: {
  readonly s: DebugStats;
  readonly history: StoreSnapshot["history"];
}) {
  return (
    <div className="debug-grid">
      <TimeChart
        label="presented"
        points={history.present}
        floor={20}
        reference={16.7}
      />
      <TimeChart
        label="on screen"
        points={history.shown}
        floor={20}
        reference={16.7}
      />
      <TimeChart
        label="display"
        points={history.raf}
        floor={20}
        reference={16.7}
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
      <Spark label="trim" values={s.series.trim} />
      <Spark label="tick" values={s.series.tick} />
    </div>
  );
}

export function DebugPanel({
  pacing,
  onCyclePacing,
  framesPerSecond,
  device,
  audioRing,
  rateOn,
  onToggleRate,
  videoDelayOn,
  onToggleVideoDelay,
  onOpenLab,
}: {
  readonly pacing: PacingMode;
  readonly onCyclePacing: () => void;
  readonly framesPerSecond: number;
  readonly device: DeviceTiming | null;
  readonly audioRing: boolean;
  readonly rateOn: boolean;
  readonly onToggleRate: () => void;
  readonly videoDelayOn: boolean;
  readonly onToggleVideoDelay: () => void;
  readonly onOpenLab: () => void;
}) {
  // The store hands over a new snapshot on every publish, so the charts update.
  const snapshot = useSyncExternalStore(subscribeStats, getSnapshot);
  const stats = snapshot.stats;
  const [page, setPage] = useState<Page>("status");
  // Audio mode without the shared ring falls back to the wall clock; say so.
  const label =
    pacing === "audio" && !audioRing
      ? `${PACING_LABELS[pacing]} (no ring)`
      : PACING_LABELS[pacing];
  return (
    <div className="debug-panel" aria-label="Debug view">
      <div className="debug-tabs">
        {(["status", "charts"] as const).map((name) => (
          <button
            key={name}
            className={page === name ? "debug-button active" : "debug-button"}
            type="button"
            onClick={() => setPage(name)}
          >
            {name}
          </button>
        ))}
      </div>
      <div className="debug-controls">
        <Control label="pacing">
          <button
            className="debug-button"
            type="button"
            onClick={onCyclePacing}
          >
            {label}
          </button>
        </Control>
        <Control label="rate">
          <button className="debug-button" type="button" onClick={onToggleRate}>
            {rateOn ? "on" : "off"}
          </button>
        </Control>
        <Control label="video delay">
          <button
            className="debug-button"
            type="button"
            onClick={onToggleVideoDelay}
          >
            {videoDelayOn ? "on" : "off"}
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
      ) : page === "status" ? (
        <div className="debug-grid">
          <StatusCells
            s={stats}
            framesPerSecond={framesPerSecond}
            device={device}
          />
        </div>
      ) : (
        <ChartsPage s={stats} history={snapshot.history} />
      )}
    </div>
  );
}
