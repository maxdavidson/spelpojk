/**
 * Timer behaviour suite: how requestAnimationFrame, setTimeout, setInterval,
 * postMessage, Atomics.wait and the audio clock behave, on the page and in a
 * dedicated worker. Plain JavaScript on purpose: it is served from public/ without
 * bundling, so it runs exactly as written, on the device as on the desktop.
 *
 * Run it from /timer-suite.html (press Run all), or from the command line with
 * `npm run timer-suite`. Every result is a number in milliseconds, summarised as
 * min, median, mean, p95, p99 and max.
 */

function round(x) {
  return Math.round(x * 100) / 100;
}

function summarize(values) {
  const v = values.filter((x) => Number.isFinite(x)).sort((a, b) => a - b);
  const n = v.length;
  if (n === 0) {
    return { n: 0 };
  }
  const at = (p) => v[Math.min(n - 1, Math.floor(p * n))];
  return {
    n,
    min: round(v[0]),
    median: round(at(0.5)),
    mean: round(v.reduce((a, b) => a + b, 0) / n),
    p95: round(at(0.95)),
    p99: round(at(0.99)),
    max: round(v[n - 1]),
  };
}

/** The gaps between consecutive timestamps. */
function gaps(stamps) {
  return stamps.slice(1).map((t, i) => t - stamps[i]);
}

/** The least-squares slope of ys against xs, or null when it cannot be fitted. */
function slope(xs, ys) {
  const n = xs.length;
  if (n < 2) {
    return null;
  }
  const mx = xs.reduce((a, b) => a + b, 0) / n;
  const my = ys.reduce((a, b) => a + b, 0) / n;
  let sxy = 0;
  let sxx = 0;
  for (let i = 0; i < n; i += 1) {
    sxy += (xs[i] - mx) * (ys[i] - my);
    sxx += (xs[i] - mx) ** 2;
  }
  return sxx > 0 ? sxy / sxx : null;
}

function sleep(ms) {
  return new Promise((done) => setTimeout(done, ms));
}

/** Keep the thread busy for `ms`, as a long task would. */
function busy(ms) {
  const end = performance.now() + ms;
  while (performance.now() < end) {
    // spin
  }
}

// ---- timing primitives: each returns the timestamps it saw ----------------

/** `count` animation frames: the performance.now() time and the frame's own timestamp. */
function frames(count) {
  return new Promise((done) => {
    const now = [];
    const stamp = [];
    const step = (t) => {
      now.push(performance.now());
      stamp.push(t);
      if (now.length < count) {
        requestAnimationFrame(step);
      } else {
        done({ now, stamp });
      }
    };
    requestAnimationFrame(step);
  });
}

/** `count` setTimeout calls, each scheduled from the last one. */
function chainedTimeout(delay, count) {
  return new Promise((done) => {
    const stamps = [];
    const step = () => {
      stamps.push(performance.now());
      if (stamps.length < count) {
        setTimeout(step, delay);
      } else {
        done(stamps);
      }
    };
    setTimeout(step, delay);
  });
}

/** setInterval at `delay` for `duration` ms. */
function intervalFor(delay, duration) {
  return new Promise((done) => {
    const stamps = [];
    const id = setInterval(() => stamps.push(performance.now()), delay);
    setTimeout(() => {
      clearInterval(id);
      done(stamps);
    }, duration);
  });
}

/** `count` requestIdleCallback calls, each scheduled from the last one. */
function chainedIdle(count) {
  return new Promise((done) => {
    const stamps = [];
    const step = () => {
      stamps.push(performance.now());
      if (stamps.length < count) {
        requestIdleCallback(step);
      } else {
        done(stamps);
      }
    };
    requestIdleCallback(step);
  });
}

/** Round trips over a MessageChannel: the time each message took there and back. */
function channelRoundTrips(count) {
  return new Promise((done) => {
    const { port1, port2 } = new MessageChannel();
    const rtts = [];
    port2.onmessage = (event) => port2.postMessage(event.data);
    port1.onmessage = (event) => {
      rtts.push(performance.now() - event.data);
      if (rtts.length < count) {
        port1.postMessage(performance.now());
      } else {
        port1.close();
        port2.close();
        done(rtts);
      }
    };
    port1.postMessage(performance.now());
  });
}

/** Round trips over window.postMessage. */
function windowRoundTrips(count) {
  return new Promise((done) => {
    const rtts = [];
    const onMessage = (event) => {
      if (!event.data || event.data.tag !== "timer-suite") {
        return;
      }
      rtts.push(performance.now() - event.data.t);
      if (rtts.length < count) {
        window.postMessage({ tag: "timer-suite", t: performance.now() }, "*");
      } else {
        window.removeEventListener("message", onMessage);
        done(rtts);
      }
    };
    window.addEventListener("message", onMessage);
    window.postMessage({ tag: "timer-suite", t: performance.now() }, "*");
  });
}

/** The smallest non-zero steps performance.now() takes. */
function perfResolution() {
  let last = performance.now();
  const steps = [];
  for (let i = 0; i < 200000 && steps.length < 500; i += 1) {
    const t = performance.now();
    if (t > last) {
      steps.push(t - last);
      last = t;
    }
  }
  return steps;
}

/**
 * Frames that draw on each animation frame, as the game's presenter does. Draws to
 * the canvas given (a transferred page canvas), or to a fresh OffscreenCanvas.
 */
function canvasFrames(count, canvas) {
  return new Promise((done) => {
    const target = canvas ?? new OffscreenCanvas(64, 64);
    const ctx = target.getContext("2d");
    const stamps = [];
    const step = () => {
      if (ctx) {
        ctx.fillStyle = stamps.length % 2 ? "#fff" : "#000";
        ctx.fillRect(0, 0, 64, 64);
      }
      stamps.push(performance.now());
      if (stamps.length < count) {
        requestAnimationFrame(step);
      } else {
        done(stamps);
      }
    };
    requestAnimationFrame(step);
  });
}

/** Atomics.wait(4 ms) sleeps, measured: needs shared memory. */
function atomicsSleeps(count, ms) {
  const cell = new Int32Array(new SharedArrayBuffer(4));
  const durations = [];
  for (let i = 0; i < count; i += 1) {
    const t0 = performance.now();
    Atomics.wait(cell, 0, 0, ms);
    durations.push(performance.now() - t0);
  }
  return durations;
}

// ---- the worker: the same primitives, run inside it -----------------------

/**
 * The worker's source: the functions above, as they are written, plus a message
 * handler that runs one named test and posts the values back.
 */
const WORKER_SOURCE =
  [
    round,
    summarize,
    gaps,
    slope,
    sleep,
    busy,
    frames,
    chainedTimeout,
    intervalFor,
    chainedIdle,
    perfResolution,
    atomicsSleeps,
    canvasFrames,
  ]
    .map((fn) => fn.toString())
    .join("\n") +
  `
self.onmessage = async (event) => {
  const { kind, arg } = event.data;
  let values = null;
  if (kind === "perf") values = perfResolution();
  else if (kind === "timeout") values = gaps(await chainedTimeout(arg.delay, arg.count));
  else if (kind === "interval") values = gaps(await intervalFor(arg.delay, arg.duration));
  else if (kind === "idle") values = typeof requestIdleCallback === "function" ? gaps(await chainedIdle(arg.count)) : null;
  else if (kind === "raf") values = typeof requestAnimationFrame === "function" ? gaps((await frames(arg.count)).now) : null;
  else if (kind === "raf-canvas") values = typeof requestAnimationFrame === "function" ? gaps(await canvasFrames(arg.count, arg.canvas)) : null;
  else if (kind === "atomics") values = self.crossOriginIsolated ? atomicsSleeps(arg.count, arg.ms) : null;
  else if (kind === "notify") {
    const flag = new Int32Array(arg.flag);
    const sent = new Float64Array(arg.sent);
    for (let i = 1; i <= arg.count; i += 1) {
      await sleep(arg.gapMs);
      sent[0] = performance.timeOrigin + performance.now();
      Atomics.store(flag, 0, i);
      Atomics.notify(flag, 0);
    }
    values = [];
  }
  postMessage({ kind, values });
};
`;

const WORKER_URL = URL.createObjectURL(
  new Blob([WORKER_SOURCE], { type: "text/javascript" }),
);

/** A worker that echoes every message straight back. */
const ECHO_URL = URL.createObjectURL(
  new Blob(["self.onmessage = (event) => postMessage(event.data);"], {
    type: "text/javascript",
  }),
);

function runInWorker(kind, arg, transfer = []) {
  return new Promise((done, fail) => {
    const worker = new Worker(WORKER_URL);
    worker.onmessage = (event) => {
      worker.terminate();
      done(event.data.values);
    };
    worker.onerror = (event) => {
      worker.terminate();
      fail(event.message || "worker error");
    };
    worker.postMessage({ kind, arg }, transfer);
  });
}

/** Round trips between the page and a worker that echoes. */
function workerEchoRoundTrips(count) {
  return new Promise((done) => {
    const worker = new Worker(ECHO_URL);
    const rtts = [];
    worker.onmessage = (event) => {
      rtts.push(performance.now() - event.data);
      if (rtts.length < count) {
        worker.postMessage(performance.now());
      } else {
        worker.terminate();
        done(rtts);
      }
    };
    worker.postMessage(performance.now());
  });
}

/** Run `work` while the page's main thread is busy for 30 ms in every 100 ms. */
async function withMainBusy(work) {
  const id = setInterval(() => busy(30), 100);
  try {
    return await work();
  } finally {
    clearInterval(id);
  }
}

// ---- the tests ------------------------------------------------------------

/** The clock both sides can compare: epoch milliseconds. */
const epoch = () => performance.timeOrigin + performance.now();

/**
 * Atomics.waitAsync on the page, woken by a worker's notify: how late the page
 * wakes after the worker sent it. Needs shared memory (cross-origin isolation).
 */
async function waitAsyncWakes(count, gapMs) {
  const flag = new Int32Array(new SharedArrayBuffer(4));
  const sent = new Float64Array(new SharedArrayBuffer(8));
  const worker = runInWorker("notify", {
    flag: flag.buffer,
    sent: sent.buffer,
    count,
    gapMs,
  });
  // The loop stops once the notifier has finished, so a failed worker cannot hang the page.
  let finished = false;
  worker.then(
    () => (finished = true),
    () => (finished = true),
  );
  const latencies = [];
  let seen = 0;
  for (let i = 0; i < count; i += 1) {
    const wait = Atomics.waitAsync(flag, 0, seen, 2000);
    if (wait.async) {
      await wait.value;
    }
    const woke = epoch();
    const now = Atomics.load(flag, 0);
    if (now !== seen) {
      latencies.push(woke - sent[0]);
      seen = now;
    }
    if (finished && now === seen) {
      break;
    }
  }
  await worker;
  return latencies;
}

/** Atomics.waitAsync with a timeout nobody notifies: how long the timeout took. */
async function waitAsyncTimeouts(count, ms) {
  const flag = new Int32Array(new SharedArrayBuffer(4));
  const durations = [];
  for (let i = 0; i < count; i += 1) {
    const start = epoch();
    const wait = Atomics.waitAsync(flag, 0, 0, ms);
    await wait.value;
    durations.push(epoch() - start);
  }
  return durations;
}

const waitAsyncAvailable = () =>
  typeof Atomics.waitAsync === "function" &&
  typeof SharedArrayBuffer !== "undefined" &&
  window.crossOriginIsolated;

const MAIN_TESTS = [
  {
    id: "main.raf",
    name: "requestAnimationFrame, frame gaps",
    target: 16.67,
    run: async () => gaps((await frames(300)).now),
  },
  {
    id: "main.raf-stamp",
    name: "requestAnimationFrame, timestamp gaps",
    target: 16.67,
    run: async () => gaps((await frames(300)).stamp),
  },
  {
    id: "main.timeout0",
    name: "setTimeout 0, chained",
    target: 0,
    run: async () => gaps(await chainedTimeout(0, 200)),
  },
  {
    id: "main.timeout4",
    name: "setTimeout 4, chained",
    target: 4,
    run: async () => gaps(await chainedTimeout(4, 200)),
  },
  {
    id: "main.timeout16",
    name: "setTimeout 16, chained",
    target: 16,
    run: async () => gaps(await chainedTimeout(16, 100)),
  },
  {
    id: "main.interval4",
    name: "setInterval 4 (3 s)",
    target: 4,
    run: async () => gaps(await intervalFor(4, 3000)),
  },
  {
    id: "main.interval8",
    name: "setInterval 8 (3 s)",
    target: 8,
    run: async () => gaps(await intervalFor(8, 3000)),
  },
  {
    id: "main.interval16",
    name: "setInterval 16 (3 s)",
    target: 16,
    run: async () => gaps(await intervalFor(16, 3000)),
  },
  {
    id: "main.idle",
    name: "requestIdleCallback, chained",
    target: null,
    run: async () => {
      if (typeof requestIdleCallback !== "function") {
        return null;
      }
      return gaps(await chainedIdle(100));
    },
  },
  {
    id: "main.channel",
    name: "MessageChannel round trip",
    target: 0,
    run: () => channelRoundTrips(300),
  },
  {
    id: "main.window-message",
    name: "window.postMessage round trip",
    target: 0,
    run: () => windowRoundTrips(300),
  },
  {
    id: "main.waitasync-wake",
    name: "Atomics.waitAsync, woken by a worker's notify every 20 ms",
    target: 0,
    run: async () => (waitAsyncAvailable() ? waitAsyncWakes(100, 20) : null),
  },
  {
    id: "main.waitasync-timeout4",
    name: "Atomics.waitAsync, 4 ms timeout",
    target: 4,
    run: async () => (waitAsyncAvailable() ? waitAsyncTimeouts(60, 4) : null),
  },
  {
    id: "main.perf-now",
    name: "performance.now, smallest step",
    target: null,
    run: async () => perfResolution(),
  },
  {
    id: "main.raf-busy",
    name: "requestAnimationFrame, main busy 30 ms in 100",
    target: 16.67,
    run: () => withMainBusy(async () => gaps((await frames(300)).now)),
  },
  {
    id: "main.interval4-busy",
    name: "setInterval 4, main busy 30 ms in 100",
    target: 4,
    run: () => withMainBusy(async () => gaps(await intervalFor(4, 3000))),
  },
];

const WORKER_TESTS = [
  {
    id: "worker.perf",
    name: "performance.now, smallest step",
    target: null,
    run: () => runInWorker("perf"),
  },
  {
    id: "worker.timeout4",
    name: "setTimeout 4, chained",
    target: 4,
    run: () => runInWorker("timeout", { delay: 4, count: 200 }),
  },
  {
    id: "worker.timeout16",
    name: "setTimeout 16, chained",
    target: 16,
    run: () => runInWorker("timeout", { delay: 16, count: 100 }),
  },
  {
    id: "worker.interval4",
    name: "setInterval 4 (3 s)",
    target: 4,
    run: () => runInWorker("interval", { delay: 4, duration: 3000 }),
  },
  {
    id: "worker.interval8",
    name: "setInterval 8 (3 s)",
    target: 8,
    run: () => runInWorker("interval", { delay: 8, duration: 3000 }),
  },
  {
    id: "worker.interval16",
    name: "setInterval 16 (3 s)",
    target: 16,
    run: () => runInWorker("interval", { delay: 16, duration: 3000 }),
  },
  {
    id: "worker.idle",
    name: "requestIdleCallback, chained",
    target: null,
    run: () => runInWorker("idle", { count: 100 }),
  },
  {
    id: "worker.raf",
    name: "requestAnimationFrame, frame gaps",
    target: 16.67,
    run: () => runInWorker("raf", { count: 300 }),
  },
  {
    id: "worker.raf-canvas",
    name: "requestAnimationFrame drawing to an OffscreenCanvas",
    target: 16.67,
    run: () => runInWorker("raf-canvas", { count: 300 }),
  },
  {
    id: "worker.raf-transferred",
    name: "requestAnimationFrame drawing to a transferred page canvas",
    target: 16.67,
    run: () => {
      // The app's arrangement: a page canvas, transferred to the worker to draw on.
      const el = document.createElement("canvas");
      el.width = 64;
      el.height = 64;
      el.style.width = "64px";
      el.style.height = "64px";
      document.body.appendChild(el);
      const canvas = el.transferControlToOffscreen();
      el.remove();
      return runInWorker("raf-canvas", { count: 300, canvas }, [canvas]);
    },
  },
  {
    id: "worker.atomics",
    name: "Atomics.wait 4 ms, actual sleep",
    target: 4,
    run: () => runInWorker("atomics", { count: 100, ms: 4 }),
  },
  {
    id: "worker.echo",
    name: "postMessage round trip (page to worker)",
    target: 0,
    run: () => workerEchoRoundTrips(300),
  },
  {
    id: "worker.interval4-main-busy",
    name: "worker setInterval 4, main busy 30 ms in 100",
    target: 4,
    run: () =>
      withMainBusy(() => runInWorker("interval", { delay: 4, duration: 3000 })),
  },
];

/**
 * The audio clock: the device's output timestamps, sampled ten times a second.
 * `ctx` must have been created inside a user gesture (iOS requires it).
 */
async function audioClock(ctx, seconds) {
  ctx.resume().catch(() => {});
  for (let i = 0; i < 50 && ctx.state !== "running"; i += 1) {
    await sleep(100);
  }
  const rows = [];
  const end = performance.now() + seconds * 1000;
  while (performance.now() < end) {
    const perf = performance.now();
    const ts = ctx.getOutputTimestamp ? ctx.getOutputTimestamp() : {};
    rows.push([
      perf,
      ts.performanceTime ?? 0,
      ts.contextTime ?? 0,
      ctx.currentTime,
    ]);
    await sleep(100);
  }
  const valid = rows.filter((row) => row[1] > 0 && row[2] > 0);
  const ppm = (s) => (s === null ? null : round((s - 1) * 1e6));
  const page = valid.map((row) => row[0]);
  const stamps = valid.map((row) => row[1]);
  const device = valid.map((row) => row[2] * 1000);
  const current = rows.map((row) => row[3] * 1000);
  const pageAll = rows.map((row) => row[0]);
  const result = {
    state: ctx.state,
    sampleRate: ctx.sampleRate,
    baseLatencyMs:
      ctx.baseLatency === undefined ? null : round(ctx.baseLatency * 1000),
    outputLatencyMs:
      ctx.outputLatency === undefined ? null : round(ctx.outputLatency * 1000),
    samples: valid.length,
    // The device's own timestamps should run at the page's rate.
    timestampPpm: ppm(slope(page, stamps)),
    // The device's sample clock against the page clock: its drift.
    deviceDriftPpm: ppm(slope(stamps, device)),
    // currentTime should advance at the page's rate too.
    currentTimePpm: ppm(slope(pageAll.slice(0, current.length), current)),
    distinctContextTimes: new Set(valid.map((row) => row[2])).size,
    distinctPerformanceTimes: new Set(valid.map((row) => row[1])).size,
    rows,
  };
  return result;
}

async function execute(test) {
  const group = test.id.startsWith("worker") ? "worker" : "page";
  const base = {
    id: test.id,
    name: `${group}: ${test.name}`,
    target: test.target,
  };
  try {
    const values = await test.run();
    if (values === null || values === undefined) {
      return { ...base, status: "unavailable" };
    }
    return { ...base, status: "ok", stats: summarize(values) };
  } catch (cause) {
    return { ...base, status: "error", error: String(cause) };
  }
}

/** Run every test in turn, then the audio clock. `ctx` is created by the caller's click. */
async function runSuite(ctx, onProgress) {
  const results = [];
  const tests = [...MAIN_TESTS, ...WORKER_TESTS];
  for (let i = 0; i < tests.length; i += 1) {
    onProgress(`${i + 1} of ${tests.length + 1}: ${tests[i].name}`);
    results.push(await execute(tests[i]));
  }
  onProgress(`${tests.length + 1} of ${tests.length + 1}: audio clock, 20 s`);
  let audio;
  try {
    audio = await audioClock(ctx, 20);
  } catch (cause) {
    audio = { error: String(cause) };
  }
  try {
    await ctx.close();
  } catch {
    // already closed
  }
  return {
    when: new Date().toISOString(),
    userAgent: navigator.userAgent,
    secureContext: window.isSecureContext,
    crossOriginIsolated: window.crossOriginIsolated,
    tests: results,
    audio,
  };
}

// ---- the page ------------------------------------------------------------

function renderReport(report) {
  const rows = report.tests.map((test) => {
    if (test.status !== "ok") {
      return `<tr><td>${test.name}</td><td colspan="7">${test.status}${test.error ? ": " + test.error : ""}</td></tr>`;
    }
    const s = test.stats;
    const flag =
      test.target !== null && s.n > 0 && s.p95 > test.target * 2 + 2
        ? ' class="flag"'
        : "";
    return `<tr${flag}><td>${test.name}</td><td>${s.n ?? 0}</td><td>${s.min}</td><td>${s.median}</td><td>${s.mean}</td><td>${s.p95}</td><td>${s.p99}</td><td>${s.max}</td></tr>`;
  });
  const a = report.audio;
  const audio = a.error
    ? `<p>Audio clock: ${a.error}</p>`
    : `<p>Audio clock: ${a.samples} samples · sample rate ${a.sampleRate} · latency ${a.baseLatencyMs} + ${a.outputLatencyMs} ms · device drift ${a.deviceDriftPpm} ppm · timestamps ${a.timestampPpm} ppm · currentTime ${a.currentTimePpm} ppm · distinct timestamps ${a.distinctContextTimes}</p>`;
  return `<table><thead><tr><th>test</th><th>n</th><th>min</th><th>median</th><th>mean</th><th>p95</th><th>p99</th><th>max</th></tr></thead><tbody>${rows.join("")}</tbody></table>${audio}`;
}

function setup() {
  const button = document.querySelector("#run");
  const status = document.querySelector("#status");
  const output = document.querySelector("#output");
  const reportView = document.querySelector("#report");
  const lowPower = document.querySelector("#lpm");
  const unlocked = document.querySelector("#unlocked");
  button.addEventListener("click", async () => {
    // Created here, inside the tap, because iOS only starts audio from a gesture.
    const Ctor = window.AudioContext || window.webkitAudioContext;
    const ctx = Ctor ? new Ctor() : null;
    button.disabled = true;
    output.textContent = "";
    reportView.innerHTML = "";
    if (!ctx) {
      status.textContent = "No Web Audio here: the audio clock is skipped.";
    }
    const report = await runSuite(
      ctx ?? { resume: async () => {}, close: async () => {}, state: "none" },
      (line) => {
        status.textContent = line;
      },
    );
    report.lowPowerMode = lowPower.checked;
    report.unlockedRaf = unlocked.checked;
    window.__timerReport = report;
    output.textContent = JSON.stringify(report, null, 1);
    reportView.innerHTML = renderReport(report);
    status.textContent = "Done. Copy the report below.";
    document.body.dataset.done = "1";
    button.disabled = false;
  });
  document.querySelector("#copy").addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(output.textContent);
      status.textContent = "Copied.";
    } catch {
      output.select();
      status.textContent = "Select the report and copy it.";
    }
  });
}

setup();
