// Compare two benchmark JSON files: node scripts/bench-compare.mjs before.json after.json
// Negative deltas are faster. Checksums, when present, must match.
import { readFileSync } from "node:fs";

const [beforePath, afterPath] = process.argv.slice(2);
if (!beforePath || !afterPath) {
  console.error("usage: bench-compare.mjs <before.json> <after.json>");
  process.exit(2);
}
const before = JSON.parse(readFileSync(beforePath, "utf8"));
const after = JSON.parse(readFileSync(afterPath, "utf8"));
const pct = (a, b) => `${(((b - a) / a) * 100).toFixed(1).padStart(6)}%`;

let bad = false;
console.log(
  `${"workload".padEnd(12)} ${"median ms".padStart(10)} ${"-> after".padStart(10)} ${"delta".padStart(8)} ${"min delta".padStart(10)}  checksum`,
);
for (const name of Object.keys(before)) {
  const a = before[name];
  const b = after[name];
  if (!b) {
    continue;
  }
  const same = a.checksum === undefined || a.checksum === b.checksum;
  bad ||= !same;
  console.log(
    `${name.padEnd(12)} ${a.median_ms.toFixed(4).padStart(10)} ${b.median_ms.toFixed(4).padStart(10)} ${pct(a.median_ms, b.median_ms).padStart(8)} ${pct(a.min_ms, b.min_ms).padStart(10)}  ${same ? "ok" : `MISMATCH ${a.checksum} vs ${b.checksum}`}`,
  );
}
process.exit(bad ? 1 : 0);
