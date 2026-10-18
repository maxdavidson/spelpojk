# Timers and frames on iOS: what we measured

Measurements for choosing how the emulator paces its frames and audio. Source:
the timer suite (`web/public/timer-suite.html`, `npm run timer-suite`) and the
audio lab (in the debug view, under "lab"). Numbers are medians unless stated.
Two devices so far: an iPad Pro M1 11" (Safari, iPadOS 27.2, reported as a Mac
user agent). **No iPhone numbers yet.** Everything below is the iPad until noted.

## Safari's unlocked rAF setting

Safari's experimental "unlocked requestAnimationFrame" feature removes the
default 60 fps cap on animation frames.

- **iPad Pro (all results in this doc): setting off.** Page rAF was capped at
  60 fps, so the 60 Hz figures are the cap, not the display's own rate.
- **iPhone: setting on.** The first iPhone runs will be the first with frames
  above 60 Hz. Record the state in the reports (`unlockedRaf`), which the page
  cannot detect.

## Timers, Low Power Mode off

| Request | Page | Worker |
|---|---|---|
| `setTimeout` 0 / 4 (chained) | 8 ms | 5 ms |
| `setTimeout` 16 (chained) | 20 ms | 19 ms |
| `setInterval` 4 | 8 ms | 5 ms |
| `setInterval` 8 | 12 ms | 10 ms |
| `setInterval` 16 | 20 ms | 20 ms |
| `Atomics.wait` 4 ms (worker only) | — | 5 ms |

- The page clamps its timers to about 8 ms, even for 0 or 4 ms requests.
- Worker timers run about 3 ms finer than page timers at 4 ms.
- Worker timers stay on their schedule while the page's main thread is busy for
  30 ms in every 100 (p99 5.3 ms). Page timers do not (p95 30 ms).

## Timers, Low Power Mode on

| Request | Page | Worker |
|---|---|---|
| `setTimeout` 0 / 4 / 16 | 30 ms | 5 / 5 / 20 ms |
| `setInterval` 4 / 8 / 16 | 30 ms | 5 / 10 / 20 ms |

- **Every page timer is held to a 30 ms grid.** Requests of 0, 4 or 16 ms all
  arrive at 30 ms.
- **Worker timers do not change.** The worker's audio timer is unaffected.
- Under the page's 30 ms grid, a 100 ms request arrives at 120 ms (the suite's
  own audio sampling loop shows this).

## Animation frames

| | LPM off | LPM on |
|---|---|---|
| Page `requestAnimationFrame` | 16.7 ms (60 Hz) | 33.3 ms (30 Hz) |
| Worker `requestAnimationFrame` | 18.7 ms (≈53 Hz, range 15–19) | 18.7 ms |
| Page rAF, main thread busy | p95 43 ms | p95 58 ms |

- **Page frames are capped at 30 Hz under Low Power Mode.** So the picture shows
  30 fps while the game runs at 60.
- **Worker frames are not capped by Low Power Mode**, but they are not vsync
  aligned: about 53 Hz, with 15–19 ms gaps. Whether they can be shown without
  judder is untested.
- The iPad's page rAF ran at 60 Hz, not 120 Hz. The iPhone's may differ.

## Messaging

- `postMessage` and `MessageChannel` round trips take about 0.1 ms median (page
  to worker, and back). The worst case seen is about 6 ms, once per 300.
- `performance.now()` resolves to 20 µs on both page and worker.
- `requestIdleCallback` is not available on the iPad's Safari (page or worker).

## Audio clock (`AudioContext.getOutputTimestamp`)

- Context rate 48 kHz (not 44.1). Base latency 2.7 ms, output latency 5.5 ms.
- Device clock drift measured +4 to +9 ppm; timestamps and `currentTime` within
  ±20 ppm of the page clock, with and without Low Power Mode.
- The earlier −106,800 ppm reading was a bug in our first/last-sample drift
  calculation, not a device behaviour. A least-squares fit and a plausibility
  check replaced it.
- **Still open:** some lab trials show no drift value ("—") even though the
  timestamp check passes. The lab report does not yet include the raw
  timestamps, so the cause is not known.

## Corrections to earlier readings

- The lab's percentiles are **upper bin edges**. "p50 ≤8 ms" means 4–8 ms, not
  8 ms. Earlier I read the bins as exact values, which overstated the coalescing.
  The timer suite reports exact values.
- Under Low Power Mode the display callback rate is 30 Hz, not 25 Hz.

## What this means for the design

1. **Audio production stays on a worker timer.** A 4 ms request arrives at about
   5 ms, and the worker's timer ignores both the main-thread load and Low Power
   Mode. Page timers are the wrong clock for audio.
2. **The ring must cover the worker timer's worst gap.** Observed worst gaps
   under Low Power Mode were 10–16 ms, so 768 frames (17 ms) is the minimum that
   has been clean in tests. 512 frames is not safe.
3. **The 30 fps picture cap is a page limit.** Only the page's frames and timers
   are capped. Presenting from the worker is the one way to beat the cap, and it
   must be tested for judder before we rely on it.
4. **Don't pace the game from the page's timers under Low Power Mode.** Auto
   mode still does, through the page's frames and timer. Its wall-clock path
   survives, but its ticks arrive at 30 Hz.

## iPhone (iOS 18.7, Safari 27.0.1, unlocked rAF on)

Two timer suite runs and two audio lab runs (10 s trials), unlocked rAF on.

**Timer suite, Low Power Mode off**
- Page rAF 8.3 ms (120 Hz). Page timers still clamp to 8 ms (`setTimeout` 0 and 4,
  `setInterval` 4), 12 ms (`setInterval` 8) and 20 ms (16 ms requests).
- **Worker rAF is 18.8 ms (about 53 Hz), the same as the iPad.** Unlocked rAF
  does not change the worker's frames.
- Worker timers: 5 ms (4 ms requests), 10 ms (8 ms), 20 ms (16 ms). Unchanged
  with a busy main thread.
- Audio output latency 12.4 ms (the iPad's was 5.5 ms).

**Timer suite, Low Power Mode on**
- **Page rAF falls to 41.7 ms (about 24 Hz)**, with gaps up to 100 ms. Page
  timers hold to a 30 ms grid, as on the iPad.
- Worker rAF stays 18.8 ms, and worker timers stay unchanged.
- Device clock drift +10 ppm, timestamp rate +17 ppm: plausible throughout.
- So unlocked rAF lifts the page's frame rate only when Low Power Mode is off.

**Audio lab, Low Power Mode off**
- Display callbacks p50 8–12 ms. Frames are
  presented at 60 Hz (p50 16–18 ms), with occasional two-vsync holds (p95 25–33 ms).
- Worker audio timer: about 5 ms typical, worst gap about 12 ms.
- Underruns: 768 frames 0; 1024 and 2048 frames 0; **512 frames 5** (640 silent
  frames); 8 ms timer 180; 16 ms timer 1,095.
- Device clock drift: −79 to +19 ppm, all plausible.

**Audio lab, Low Power Mode on**
- Page display callbacks fall to p50 40–50 ms, with gaps up to about 100 ms.
  Presented frames run at 30 Hz (p50 25–33 ms).
- **768 frames 0 underruns; 1024 and 2048 0; 512 frames 30 (3,828 silent
  frames).** The 768 default holds under Low Power Mode on the iPhone too.
- Page-driven auto mode: 13 underruns. Timer-driver mode: 4. Auto with the
  worker presenting: 0.
- **Worker presenting did not lift the 30 Hz cap** (presented p50 33 ms, the same
  as the page). This conflicts with the timer suite, where the worker's rAF runs
  at 53 Hz under Low Power Mode. Open question: the suite's worker has no canvas,
  and the game's presenting worker does. Test a worker rAF that draws to an
  OffscreenCanvas.
- Device drift was unreadable in the first three trials. The page froze for up
  to 8.6 s while the samples were taken, so the samples are unevenly spaced
  (0.5 to 7.6 s apart), and the drift check correctly rejected them. The other
  seven trials read −112 to +18 ppm.

## Atomics.waitAsync and worker frames (iPhone, unlocked rAF on)

**Worker frames are capped at about 53 Hz in both Low Power Mode states,** and
drawing does not change that: plain worker rAF 18.8 ms, drawing to an
OffscreenCanvas 18.8 ms, drawing to a transferred page canvas 17.9 ms (median).

**`Atomics.waitAsync` escapes the Low Power Mode throttle:**

| | LPM off | LPM on |
|---|---|---|
| Woken by a worker's notify (median) | 0.14 ms | 0.14 ms |
| 4 ms timeout (median) | 4.6 ms | 4.6 ms |
| Page `setTimeout` 4 ms (median) | 8 ms | 30 ms |

So a page can wait on a worker signal, or wait out a short timeout, at accurate
timing even when Low Power Mode holds its timers to 30 ms.

**Worker presenting under Low Power Mode (lab, unlocked rAF on):**
- Audio mode, worker presents: the worker was the presenter throughout. About
  56 frames a second presented (p50 16 ms), with zero underruns and the ring
  held at 768. About one in ten gaps was 33 ms, so some judder remains.
- Auto mode, worker presents: only about 34 frames a second. Frames still wait
  for the page's ticks, which Low Power Mode holds to about 30 Hz.
- So worker presenting lifts the 30 Hz cap only when production runs on the
  worker's own timer (audio mode). The earlier 30 Hz result from the worker
  presenter cannot be explained from that report, because it did not record
  which presenter ran.

**Low Power Mode off, 20 s, worker presents (unlocked rAF on):**
- Audio mode: 57 frames a second presented, zero underruns. About one frame in
  twenty is held for 33 ms (judder). Worker frames at 53 Hz cannot show all 60
  game frames, which explains some of the holds.
- Auto mode: 60 frames a second, all at 18 ms (smooth), but 21 underruns
  (1,462 silent frames) in 20 s. Production runs on the page's ticks, which
  pass the underruns through.
- Holds of 33 ms also appeared in audio mode with the page presenting, so the
  presenter is not the only cause. Frames that complete just after their display
  tick are held for a second tick.

**Frame queue, Low Power Mode off, unlocked rAF on (120 Hz page frames), 20 s:**
(The lab's "unlocked rAF" box was not ticked, so the report says `false`. The
setting was on.)
- Audio mode, page presenter: 60 frames a second, gaps 18 ms (median) and 20 ms
  (95th percentile), worst 23 ms. The 33 ms holds seen before the queue are gone.
- Audio mode, worker presenter: 60 frames a second, but about 3 gaps a second
  are 33 ms (95th percentile 33 ms). The worker's frames don't line up with the
  game's frames, so the worker presenter still holds.

## Unknown, and needed from the iPhone

- Does the iPhone clamp page and worker timers the same way? An iPhone may
  differ in iOS version, power management, and display rate (ProMotion is 120 Hz
  on recent Pro models).
- Its page and worker rAF rates under Low Power Mode, and whether 120 Hz changes
  the lock behaviour.
- Its audio clock: the output latency and the drift (partly answered above).

To collect them, run on the iPhone (the timer suite, then the audio lab):
1. `npm run dev:https` on the Mac. Open `https://<mac-ip>:5173/timer-suite.html`
   on the iPhone, on the same Wi-Fi, and accept the certificate.
2. Run the timer suite with Low Power Mode off, then on. Copy each report.
3. Load a game, open the lab, and run it with Low Power Mode off, then on.
   Copy each report.

The lab now has nine trials. Two of them present frames from the worker's own
animation frames (`worker presents`), to test whether that beats the page's
30 Hz cap under Low Power Mode. The report also carries the raw device timing
rows (`device.samples`), which will show why some drift readings are "—".
Headless Chrome runs the worker-presents trial at 60 Hz with no errors. Only a
device run shows whether it helps.
