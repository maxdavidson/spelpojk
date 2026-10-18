/**
 * Picture holds from a screen recording: how long each picture stayed on screen,
 * measured from the recording's frames. Needs ffmpeg on the PATH.
 *
 * Usage: node scripts/screen-holds.mjs <recording> [--threshold 2]
 *
 * A picture change is a frame whose luma differs from the one before it by more
 * than `threshold` (0 to 255 scale). The hold is the time between two changes. A
 * 60 fps recording cannot resolve less than one frame, so holds are quantised to
 * 16.7 ms, and the recorder's own timing adds up to a frame of jitter.
 *
 * Reports the same evenness terms as the lab: median, 95th percentile, maximum,
 * and the share of holds more than 25% from the median (`unevenShare`).
 */
import { execFileSync } from "node:child_process";
import { readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const args = process.argv.slice(2);
const file = args.find((arg) => !arg.startsWith("--"));
const thresholdIndex = args.indexOf("--threshold");
const threshold = thresholdIndex >= 0 ? Number(args[thresholdIndex + 1]) : 2;
// For black-and-white flips: a change is a crossing between the dark and bright levels.
const levels = args.includes("--levels");

if (!file || !Number.isFinite(threshold)) {
  console.error(
    "usage: node scripts/screen-holds.mjs <recording> [--threshold 2 | --levels]",
  );
  process.exit(1);
}

/** Per frame: its time in ms, and the luma change from the frame before. */
function frameChanges(path) {
  const metadata = join(tmpdir(), `screen-holds-${process.pid}.txt`);
  try {
    execFileSync(
      "ffmpeg",
      [
        "-hide_banner",
        "-nostats",
        "-loglevel",
        "error",
        "-i",
        path,
        "-vf",
        `signalstats,metadata=mode=print:file=${metadata}`,
        "-an",
        "-f",
        "null",
        "-",
      ],
      { stdio: ["ignore", "ignore", "inherit"] },
    );
    const lines = readFileSync(metadata, "utf8").split("\n");
    const frames = [];
    for (const line of lines) {
      const time = line.match(/pts_time:([\d.]+)/);
      if (time) {
        frames.push({ t: Number(time[1]) * 1000, diff: 0, avg: 0 });
      }
      const diff = line.match(/lavfi\.signalstats\.YDIF=([\d.]+)/);
      if (diff && frames.length > 0) {
        frames[frames.length - 1].diff = Number(diff[1]);
      }
      const avg = line.match(/lavfi\.signalstats\.YAVG=([\d.]+)/);
      if (avg && frames.length > 0) {
        frames[frames.length - 1].avg = Number(avg[1]);
      }
    }
    return frames;
  } finally {
    rmSync(metadata, { force: true });
  }
}

/** The holds between picture changes, in ms, oldest first. */
/** Frames where the picture crosses between its dark and bright levels. */
function levelChanges(frames) {
  const values = frames.map((frame) => frame.avg);
  const mid = (Math.min(...values) + Math.max(...values)) / 2;
  const changes = [];
  let bright = null;
  for (const frame of frames) {
    const state = frame.avg > mid;
    if (bright !== null && state !== bright) {
      changes.push(frame);
    }
    bright = state;
  }
  return changes;
}

function holdsOf(frames) {
  const changes = levels
    ? levelChanges(frames)
    : frames.filter((frame, i) => i > 0 && frame.diff > threshold);
  const holds = [];
  for (let i = 1; i < changes.length; i += 1) {
    holds.push(changes[i].t - changes[i - 1].t);
  }
  return { holds, changes: changes.length };
}

function evenness(values) {
  const sorted = [...values].sort((a, b) => a - b);
  const at = (p) =>
    sorted[Math.min(sorted.length - 1, Math.floor(p * sorted.length))];
  const median = at(0.5);
  const off = values.filter((v) => Math.abs(v - median) > 0.25 * median).length;
  return {
    count: values.length,
    medianMs: round(median),
    p95Ms: round(at(0.95)),
    maxMs: round(sorted.at(-1)),
    unevenShare: round(off / values.length, 3),
  };
}

const round = (x, places = 2) => Math.round(x * 10 ** places) / 10 ** places;

const frames = frameChanges(file);
if (frames.length < 3) {
  console.error("too few frames in the recording");
  process.exit(1);
}
const seconds = (frames.at(-1).t - frames[0].t) / 1000;
const { holds, changes } = holdsOf(frames);
const counts = new Map();
for (const ms of holds) {
  const refreshes = Math.round(ms / (1000 / 60));
  counts.set(refreshes, (counts.get(refreshes) ?? 0) + 1);
}

console.log(`recording: ${file}`);
console.log(
  `frames: ${frames.length} over ${round(seconds, 1)} s, threshold ${threshold}`,
);
console.log(
  `picture changes: ${changes} (${round(changes / seconds, 1)} per s)`,
);
console.log(`holds: ${JSON.stringify(evenness(holds))}`);
console.log(
  `holds in 16.7 ms refreshes: ${[...counts.entries()]
    .sort((a, b) => a[0] - b[0])
    .map(([n, c]) => `${n}×${c}`)
    .join("  ")}`,
);
