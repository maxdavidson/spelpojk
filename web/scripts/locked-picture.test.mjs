// Checks the locked picture's steps against frames made in jittery bursts, as the
// audio timer makes them. Run with `npm test`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { LockedPicture } from "../src/emulator/lockedPicture.ts";

/** A deterministic random source, so a failure can be repeated. */
function random(seed) {
  let s = seed;
  return () => {
    s = (s * 1664525 + 1013904223) % 2 ** 32;
    return s / 2 ** 32;
  };
}

/**
 * Steps between the frames shown over `ticks` ticks at `hz`. Frames complete at
 * 60 fps, but only when a 4 ms timer (with jitter and the odd 30 ms stall) runs.
 * `missed` lists ticks that never arrive.
 */
function steps(hz, ticksPerFrame, { ticks = 1800, missed = [] } = {}) {
  const rand = random(7);
  const picture = new LockedPicture();
  const counts = {};
  let made = 0;
  let timer = 0;
  let last = -1;
  let lastTick = 0;
  for (let tick = 1; tick <= ticks; tick += 1) {
    if (missed.includes(tick)) {
      continue;
    }
    const t = (tick * 1000) / hz;
    while (timer < t) {
      // The ring holds 16 ms ahead of the device.
      made = Math.max(made, Math.floor(((timer + 16) * 60) / 1000));
      timer += 4 + rand() * (rand() < 0.02 ? 30 : 3);
    }
    const shown = picture.due(
      made,
      lastTick === 0 ? 0 : t - lastTick,
      ticksPerFrame,
    );
    lastTick = t;
    if (last >= 0 && shown !== last) {
      counts[shown - last] = (counts[shown - last] ?? 0) + 1;
    }
    last = shown;
  }
  return counts;
}

test("30 Hz steps by 2 frames, and by 4 over a missed tick", () => {
  const counts = steps(30, 0.5, { missed: [900] });
  assert.equal(counts[4], 1, JSON.stringify(counts));
  assert.ok((counts[2] ?? 0) >= 1790, JSON.stringify(counts));
});

test("60 Hz steps by 1 frame", () => {
  const counts = steps(60, 1);
  assert.ok((counts[1] ?? 0) >= 1790, JSON.stringify(counts));
});

test("120 Hz shows each frame for two ticks", () => {
  const counts = steps(120, 2, { ticks: 3600 });
  assert.ok((counts[1] ?? 0) >= 1790, JSON.stringify(counts));
});
