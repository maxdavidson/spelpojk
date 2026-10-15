// Frame-time baseline for the wasm core (micro-op plan, phase 0).
//
// Loads the node-target wasm glue that `npm run build:node` (in wasm/)
// writes to wasm/.bench, runs `tick_to_vblank` for a fixed number of frames
// of dmg-acid2, and prints the median and mean milliseconds per frame.
// Node's V8 is not a browser, so this is a baseline for relative change
// (the phase 3 gate), not an absolute browser number.

import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const here = fileURLToPath(new URL(".", import.meta.url));
const { Engine } = require(`${here}../../wasm/.bench/spelpojk_wasm.cjs`);

const ROM = `${here}../../core/tests/roms/dmg-acid2.gb`;
const WARMUP_FRAMES = 60;
const MEASURED_FRAMES = 600;
// One frame is at most 154 lines of 456 dots; the bound only guards a stuck LCD.
const MAX_CYCLES_PER_FRAME = 70_224 * 2;

const engine = new Engine(readFileSync(ROM));

function runFrame() {
  engine.tick_to_vblank(MAX_CYCLES_PER_FRAME);
}

for (let i = 0; i < WARMUP_FRAMES; i++) runFrame();

const samples = [];
for (let i = 0; i < MEASURED_FRAMES; i++) {
  const start = performance.now();
  runFrame();
  samples.push(performance.now() - start);
}

const sorted = [...samples].sort((a, b) => a - b);
const median = sorted[Math.floor(sorted.length / 2)];
const mean = samples.reduce((sum, ms) => sum + ms, 0) / samples.length;

console.log(
  JSON.stringify({
    rom: "dmg-acid2.gb",
    runtime: `node ${process.version}`,
    frames: MEASURED_FRAMES,
    medianMsPerFrame: Number(median.toFixed(3)),
    meanMsPerFrame: Number(mean.toFixed(3)),
    framesCompleted: engine.frames_completed(),
  }),
);
