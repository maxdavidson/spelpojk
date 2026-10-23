// Runs the timer suite in headless Chrome and prints the results.
//
//   npm run timer-suite -- [url] [report.json]
//
// The url defaults to the dev server's /research/timer-suite.html. The suite needs
// the dev server running (npm run dev:https). The report is written to the second
// argument.
import { writeFileSync } from "node:fs";
import { chromium } from "playwright-core";

const url =
  process.argv[2] ?? "https://localhost:5173/research/timer-suite.html";
const out = process.argv[3] ?? "timer-suite-report.json";
const CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";

const browser = await chromium.launch({
  executablePath: CHROME,
  headless: true,
});
// The dev server serves HTTPS with a self-signed certificate.
const page = await browser.newPage({ ignoreHTTPSErrors: true });
const errors = [];
page.on("pageerror", (error) => errors.push(error.message));
await page.goto(url);
await page.click("#run");
await page.waitForFunction(() => document.body.dataset.done === "1", null, {
  timeout: 600_000,
});
const report = await page.evaluate(() => window.__timerReport);
await browser.close();

writeFileSync(out, JSON.stringify(report, null, 1));
const cell = (v) => (v === undefined || v === null ? "-" : String(v));
for (const test of report.tests) {
  if (test.status !== "ok") {
    console.log(
      `${test.name.padEnd(48)} ${test.status}${test.error ? `: ${test.error}` : ""}`,
    );
    continue;
  }
  const s = test.stats;
  console.log(
    `${test.name.padEnd(48)} n=${cell(s.n).padStart(5)} median=${cell(s.median).padStart(7)} p95=${cell(s.p95).padStart(7)} p99=${cell(s.p99).padStart(7)} max=${cell(s.max).padStart(8)}`,
  );
}
const a = report.audio;
console.log(
  a.error
    ? `audio clock: ${a.error}`
    : `audio clock: ${a.samples} samples, rate ${a.sampleRate}, device drift ${a.deviceDriftPpm} ppm, timestamps ${a.timestampPpm} ppm, currentTime ${a.currentTimePpm} ppm`,
);
if (errors.length) {
  console.log("page errors:", errors);
}
console.log(`report written to ${out}`);
