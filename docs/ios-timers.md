# Pacing and presentation: decision record

Last updated 2026-10-18. This records what we decided, what the evidence is, and
what is still open. Measurements are from one iPhone (iOS 27.0.1; the user agent's "OS 18_7" is pinned by Safari, so it does not show the version; unlocked rAF on) and one iPad (iPadOS 27.2 beta, unlocked rAF off). **No desktop or
Android measurements yet.**

## Decision so far

- **Master clock: audio mode.** The audio ring sets the game's speed from the device
  clock. Under Low Power Mode (LPM) it was the only pacing with no underruns: 0 to 1
  in 20 s, against 19 to 31 for auto and timer drivers.
- **Presenter: the page, by default.** The worker presenter draws about 60 fps on the
  iPhone, but 7.7% of its gaps are 33 ms (judder). The page presenter had 0 to 0.8%
  of gaps off the median in every run, LPM on or off.
- **Adaptive presenter: removed.** Under LPM in auto mode it switched to the worker
  and had 31 underruns. The page presenter had 19 in the same setting.
- **Default pacing: still `auto`.** Audio mode is the recommended default, but it
  waits for the hybrid test below.

## Code as it stands

- Pacing modes: `auto` (page ticks, timer when the page's frames run slow) and
  `audio`. Frame, wall-clock and timer modes were removed.
- Presenter: `page` (default) or `worker`, set from the lab or the debug view.
- Lock: the pacer also locks to 30 Hz ticks, at two game frames a tick (0.5 ticks per
  frame). It engages only when the ticks are 33.3 ms apart. The 30 ms timer grid under
  Low Power Mode does not lock, so with the timer fallback on nothing changes. Checked
  with synthetic ticks: 33.3 ms locks, 30 ms and 41.7 ms do not, 16.7 ms locks at 1.
- Lab: three trials, `audio · 768 · 4 ms`, the same with the worker presenting, and
  `auto · page frames` as the reference. Each trial stamps its own Low Power Mode and
  unlocked-rAF settings.
- Debug view: pacing, rate control, video delay (one extra frame of picture delay,
  to compare with the sound), and the lab.
- Tools: `web/public/cadence.html` flips the screen on a known schedule, and
  `web/scripts/screen-holds.mjs` measures the holds in a screen recording
  (`--levels` for black-and-white flips).

## Evidence, iPhone lab runs (20 s trials, evenness metrics)

"Uneven" is the share of presented gaps more than 25% from the median.

| Trial | LPM | Presenter | Underruns | Presented p50 / p95 / max (ms) | Uneven |
|---|---|---|---|---|---|
| audio 768, 4 ms | off | page | 7 (895 silent) | 16.7 / 18.5 / 27.7 | 0.8% |
| audio 768, 4 ms | off | worker | 0 | 15.4 / 30.7 / 33.0 | 7.8% |
| auto, page frames | off | page | 0 | 16.7 / 17.7 / 21.8 | 0.2% |
| audio 768, 4 ms | on | page | 1 | 29.9 / 32.4 / 33.6 | 0% |
| audio 768, 4 ms | on | worker | 0 | 15.5 / 30.9 / 33.8 | 7.7% |
| auto, page frames | on | page | 19 | 29.9 / 32.1 / 35.1 | 0.1% |
| auto, adaptive (removed) | on | worker | 31 | 31.8 / 34.5 / 35.5 | 13.6% |

- The 7 underruns in the first LPM-off trial are unexplained. 895 silent frames is
  about 7 × 128, so they may be one stall.
- Under LPM the page's draws follow the 4 ms timer's 30 ms grid, not animation frames.
- The lab's on-screen series cannot judge LPM: the page samples at about 24 Hz.

## Evidence, screen recordings (iPhone, 60 fps capture)

Brightness-based hold analysis of the recordings. Mode and LPM state come from the
page label and the battery icon (yellow in LPM).

- **Recorder check:** `flip2` (2 Hz) gives 500 ms holds, and `flip10` (10 Hz) gives
  100 ms holds, both with 0% uneven. The recorder resolves slow flips.
- **Page frames under LPM** (`raf`, 30 Hz): 90% of holds are two refreshes, 10% uneven.
- **Worker** (about 53 Hz): 91% one-refresh holds, 9% uneven. This is the beat judder
  from 53 Hz on a 60 Hz screen.
- **Timer grid under LPM** (`timer4`, a fresh page): the page reported 30.0 ms gaps,
  and 73% of on-screen holds were two refreshes, 27% uneven. About 10% of holds were
  four refreshes, which look like a missed draw. About 26 picture changes were seen
  a second, against about 33 draws, so some draws may be missed by the recorder.
  The page-frame comparison lost changes too, so this comparison is provisional.
- **Unexplained:** an 8 ms `timer4` gap in an LPM-on video (12:09). The battery icon
  was yellow, which points to LPM on, but the timer ran at 8 ms, not 30 ms. It may be
  the page's state, or LPM may not have applied when that page loaded.

## Low Power Mode rate drop (observed, iPhone, 2026-10-18)

- With Low Power Mode on, page frames start at 30 Hz, then drop to 24 Hz (40 ms gaps)
  after a while. The first drop took about 400 frames, and later drops about 40.
- A pinch or other touch restores 30 Hz. Screen recording also holds 30 Hz, so the
  24 Hz state cannot be filmed on the iPhone.
- The lab trial that read 41.7 ms ran with no touches, so it was in the 24 Hz state.
- Likely Safari throttling of animation frames after a period without input. Not
  confirmed from documentation.
- To check: the debug view's "page … Hz" reading during play with the touch controls,
  and again left untouched for 60 s.

## Platforms

- **iPhone:** audio mode with the page presenter is the best supported choice, with
  and without LPM. Latency is not measured (output latency 12.4 to 15.3 ms).
- **iPad:** page frames are capped at 60 fps (unlocked rAF off). Audio mode has not
  been run on it.
- **Desktop and Android:** no measurements. The literature suggests audio-driven
  timing with dynamic rate control (RetroArch's approach), and that a 144 Hz display
  without VRR gives 2-and-3-refresh holds for 60 fps content. Neither is tested here.

## Open questions and next tests

1. **Recorder check at 30 Hz without LPM: done.** `raf2` (page frames every second
   frame, unlocked rAF off, LPM off, 15 s recording): 99% of holds were two refreshes,
   0.7% uneven. The recorder is reliable at 30 Hz, so the LPM losses are real.
2. **Hybrid test (built: lab trial `audio · 768 frames · page frames only`):** under LPM, audio mode with the page frames driving the ticks,
   with the timer fallback off. Check underruns (the audio ring does not depend on
   the ticks), and screen-record the result. If it stays at 0 to 1 underruns and the
   screen shows 90% two-refresh holds, it becomes the default.
3. **Timer grid replication:** repeat `timer4` on a fresh page with LPM on, to settle
   the 8 ms result.
4. **Latency:** the click-to-photon test (camera or screen recording) and the
   iOS `baseLatency`, `outputLatency` and `expectedDisplayTime` readings.
5. **Desktop and iPad:** the lab and the timer suite, at 60, 120 and 144 Hz.
6. **Background recovery:** `resume()` after backgrounding (open iOS bugs).
7. **Video frame callback path:** `cadence.html?mode=vfc` draws a canvas captured into a
   playing video, and counts `requestVideoFrameCallback` calls. Untested on device. A gap
   near 16.7 ms under Low Power Mode would be the first sign of a clock the cap does not
   reach. Gaps near 33 or 42 ms mean the same cap applies.
   **Result (user report, iPhone, LPM on):** autoplay is refused when the page loads with
   Low Power Mode on, but a click starts playback. After that the callbacks lock to 30 Hz
   and stay there. The video path is capped too. Gap figure not yet read from the label.

## Notes

- The lab's percentiles are upper bin edges, not exact values.
- The unlocked-rAF setting is WebKit's "Prefer Page Rendering Updates near 60fps"
  flag. The page cannot read it; the lab report records it, and frame gaps show it
  (8.3 ms on, 16.7 ms off at 60 Hz).
- The Opus review of the iPhone runs (reasoning only) raised points still unverified:
  WebKit may throttle canvas commits with rAF, and 895 silent frames may be one stall.
