/**
 * The debug view: the frame pacing, the audio clock and the audio ring, live.
 * It sits over the top of the picture, and is shown from a tap on the frame rate.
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
import { getHistory, getStats, subscribeStats } from "../emulator/debugStore";
import type { Sample } from "../emulator/timeseries";
import { PACING_LABELS, type PacingMode } from "../emulator/pacingModes";

const SPARK_WIDTH = 120;
const SPARK_HEIGHT = 26;

function Row({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="debug-row">
      <span>{label}</span>
      <span>{children}</span>
    </div>
  );
}

/** A graph of the recent values, scaled to their own range. */
function Spark({
  label,
  values,
}: {
  label: string;
  values: readonly number[];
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
    <div className="debug-spark-row">
      <span>{label}</span>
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

function Rows({
  s,
  framesPerSecond,
}: {
  s: DebugStats;
  framesPerSecond: number;
}) {
  const pageHz = usePageRefresh();
  const locked = s.ticksPerFrame > 0;
  return (
    <>
      <Row label="refresh">
        worker{" "}
        {s.driver === "frame" && s.refreshHz > 0
          ? `${s.refreshHz.toFixed(2)} Hz`
          : "—"}{" "}
        · page {pageHz > 0 ? `${pageHz.toFixed(2)} Hz` : "—"}
      </Row>
      <Row label="driver">
        {s.driver === "timer" ? "timer (frames slow)" : "page frames"}
      </Row>
      <Row label="lock">
        {locked ? `${s.ticksPerFrame} tick/frame` : "wall clock"}
      </Row>
      <Row label="frames">
        {framesPerSecond.toFixed(1)}/s · longest hold {s.longestHoldTicks} ticks
      </Row>
      <Row label="tick">
        {s.tickMs.toFixed(2)} ms · spread {s.tickSpreadMs.toFixed(2)} ms
      </Row>
      <Row label="delivery">
        {s.deliveryMs.toFixed(2)} ms median · worst {s.deliveryMaxMs.toFixed(2)}{" "}
        ms
      </Row>
      <Row label="clock">
        {Math.round(s.clockHz)} Hz · due {Math.round(s.cyclesPerSecond)}
      </Row>
      <Row label="trim">
        {(s.trim * 100).toFixed(3)} % · rate control{" "}
        {s.rateControlOn ? "on" : "off"}
      </Row>
      <Row label="ring">
        {s.fill} of {RING_FRAMES} · {s.fillMin}–{s.fillMax} · target {s.target}
      </Row>
      <Row label="audio">
        underruns {s.underrunBlocks} · silent {s.silentFrames} · dropped{" "}
        {s.overflowFrames}
      </Row>
      <Row label="output">
        {s.sampleRate} Hz · {s.stalled ? "stalled" : "flowing"}
      </Row>
      <Row label="tick run">
        owed {s.owed} · ran {s.advanced}
      </Row>
      <Spark label="fill" values={s.series.fill} />
      <Spark label="trim" values={s.series.trim} />
      <Spark label="tick" values={s.series.tick} />
    </>
  );
}

/** The span of time the charts show, in milliseconds. */
const CHART_MS = 20000;
const CHART_WIDTH = 300;
const CHART_HEIGHT = 40;

/**
 * Values against time: the newest at the right, the last 20 s shown. `floor` is
 * the least the scale reaches, and `reference` is a normal value, drawn dashed.
 */
function TimeChart({
  label,
  points,
  unit,
  floor,
  reference,
}: {
  label: string;
  points: readonly Sample[];
  unit: string;
  floor: number;
  reference: number;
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
      <Row label={label}>
        {last === undefined ? "—" : `${last.toFixed(1)} ${unit}`} · max{" "}
        {peak.toFixed(1)} · scale {scale.toFixed(0)}
      </Row>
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

export function DebugPanel({
  pacing,
  onCyclePacing,
  framesPerSecond,
  device,
  audioRing,
  rateOn,
  onToggleRate,
  onOpenLab,
}: {
  pacing: PacingMode;
  onCyclePacing: () => void;
  framesPerSecond: number;
  device: DeviceTiming | null;
  audioRing: boolean;
  rateOn: boolean;
  onToggleRate: () => void;
  onOpenLab: () => void;
}) {
  const stats = useSyncExternalStore(subscribeStats, getStats);
  // Audio mode without the shared ring falls back to the wall clock; say so.
  const label =
    pacing === "audio" && !audioRing
      ? `${PACING_LABELS[pacing]} (no ring)`
      : PACING_LABELS[pacing];
  return (
    <div className="debug-panel" aria-label="Debug view">
      <Row label="pacing">
        <button className="debug-button" type="button" onClick={onCyclePacing}>
          {label}
        </button>
      </Row>
      <Row label="device">
        {device?.latencyMs != null ? `${device.latencyMs.toFixed(1)} ms` : "—"}{" "}
        · clock{" "}
        {device?.driftPpm != null
          ? `${device.driftPpm >= 0 ? "+" : ""}${device.driftPpm.toFixed(0)} ppm`
          : "—"}
      </Row>
      <Row label="rate control">
        <button className="debug-button" type="button" onClick={onToggleRate}>
          {rateOn ? "on" : "off"}
        </button>
      </Row>
      <Row label="lab">
        <button className="debug-button" type="button" onClick={onOpenLab}>
          open
        </button>
      </Row>
      {stats === null ? (
        "Waiting for the emulator…"
      ) : (
        <>
          <Rows s={stats} framesPerSecond={framesPerSecond} />
          <TimeChart
            label="video · presented frame"
            points={getHistory("present")}
            unit="ms"
            floor={20}
            reference={16.7}
          />
          <TimeChart
            label="video · display callback"
            points={getHistory("raf")}
            unit="ms"
            floor={20}
            reference={16.7}
          />
          <TimeChart
            label="audio · timer on worker"
            points={getHistory("audioTimer")}
            unit="ms"
            floor={8}
            reference={4}
          />
          <TimeChart
            label="audio · ring fill"
            points={getHistory("fill")}
            unit="fr"
            floor={1024}
            reference={stats.target}
          />
        </>
      )}
    </div>
  );
}
