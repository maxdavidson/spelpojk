// Throughput benchmark for the wasm build; mirrors core/benches/engine.rs.
//
// node bench/bench.mjs [--json] [--dist debug|release] [--dist-dir <path>] [filter]
// Env: BENCH_FRAMES (frames per run, default 3000), BENCH_JSON=1.
//
// The checksum is FNV-1a over the last completed frame (each u16 pixel as two
// little-endian bytes), so it must equal the native value.

import { readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const FRAME_CYCLES = 154 * 456;
const WARMUP_FRAMES = 60;
const RUNS = 5;
const FPS = 59.7275;

const here = dirname(fileURLToPath(import.meta.url));
const romRoot = resolve(here, "../../core/tests/roms");
const WORKLOADS = [
  ["dmg-acid2", "dmg-acid2.gb"],
  ["cgb-acid2", "cgb-acid2.gbc"],
  ["cpu_instrs", "blargg/cpu_instrs_individual/01-special.gb"],
  ["dmg_sound", "blargg/dmg_sound_singles/01-registers.gb"],
];

let json = process.env.BENCH_JSON === "1";
let dist = "release";
let distDir = null;
let filter = "";
const args = process.argv.slice(2);
for (let i = 0; i < args.length; i++) {
  const arg = args[i];
  if (arg === "--json") {
    json = true;
  } else if (arg === "--dist") {
    dist = args[++i];
  } else if (arg === "--dist-dir") {
    distDir = resolve(args[++i]);
  } else if (!arg.startsWith("-")) {
    filter = arg;
  } else {
    console.error(`unknown option ${arg}`);
    process.exit(2);
  }
}
if (distDir === null) {
  if (dist !== "debug" && dist !== "release") {
    console.error("--dist must be debug or release");
    process.exit(2);
  }
  distDir = resolve(here, "../dist", dist);
}
const frames = Number(process.env.BENCH_FRAMES ?? 3000);

const glue = await import(
  pathToFileURL(join(distDir, "spelpojk_wasm.js")).href
);
glue.initSync({
  module: readFileSync(join(distDir, "spelpojk_wasm_bg.wasm")),
});

function fnv1a(pixels) {
  let hash = 0x811c9dc5;
  for (const pixel of pixels) {
    hash = Math.imul(hash ^ (pixel & 0xff), 0x01000193);
    hash = Math.imul(hash ^ (pixel >> 8), 0x01000193);
  }
  return (hash >>> 0).toString(16).padStart(8, "0");
}

function run(rom) {
  const engine = new glue.Engine(readFileSync(join(romRoot, rom)));
  for (let i = 0; i < WARMUP_FRAMES; i++) {
    engine.tickCycles(FRAME_CYCLES);
  }
  const samples = [];
  for (let r = 0; r < RUNS; r++) {
    const start = process.hrtime.bigint();
    for (let i = 0; i < frames; i++) {
      engine.tickCycles(FRAME_CYCLES);
    }
    const ns = Number(process.hrtime.bigint() - start);
    samples.push(ns / 1e6 / frames);
  }
  samples.sort((a, b) => a - b);
  const pixels = new Uint16Array(160 * 144);
  engine.copyCompletedFrameBgr555(pixels);
  engine.free();
  return {
    median_ms: samples[RUNS >> 1],
    min_ms: samples[0],
    checksum: fnv1a(pixels),
  };
}

const results = {};
for (const [name, rom] of WORKLOADS) {
  if (name.includes(filter)) {
    results[name] = run(rom);
  }
}

if (json) {
  console.log(JSON.stringify(results));
} else {
  console.log(
    `wasm | ${distDir} | node ${process.version} | ${frames} frames x ${RUNS} runs, ${WARMUP_FRAMES} warm-up`,
  );
  console.log(
    `${"workload".padEnd(12)} ${"median ms".padStart(10)} ${"min ms".padStart(10)} ${"x realtime".padStart(11)}  checksum`,
  );
  for (const [name, r] of Object.entries(results)) {
    const rt = `${(1000 / FPS / r.median_ms).toFixed(0)}x`;
    console.log(
      `${name.padEnd(12)} ${r.median_ms.toFixed(4).padStart(10)} ${r.min_ms.toFixed(4).padStart(10)} ${rt.padStart(11)}  ${r.checksum}`,
    );
  }
}
