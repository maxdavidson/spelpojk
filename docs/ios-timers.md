# Pacing and presentation: decision record

Recorded 2026-10-18, on one iPhone (iOS 27.0.1, unlocked rAF on) and one iPad
(iPadOS 27.2 beta, unlocked rAF off). The measured figures are not kept here,
because they change with each build; the decisions and the open questions are.
**No desktop or Android measurements yet.**

## Decision so far

- **Master clock: audio mode.** The audio ring sets the game's speed from the
  device clock. Under Low Power Mode (LPM) it was the only pacing with no
  underruns; the auto and timer drivers had underruns in the same setting.
- **Presenter: the page, by default.** The worker presenter drew with visible
  judder on the iPhone. The page presenter's frame gaps stayed even in every
  run, LPM on or off.
- **Adaptive presenter: removed.** Under LPM in auto mode it switched to the
  worker and had more underruns than the page presenter did in the same setting.
- **Default pacing: still `auto`.** Audio mode is the recommended default, but
  it waits for the hybrid test below.

## Code as it stands

- Pacing modes: `auto` (page ticks, timer when the page's frames run slow) and
  `audio`. Frame, wall-clock and timer modes were removed.
- Presenter: `page` (default) or `worker`, set from the lab or the debug view.
- Lock: the pacer also locks to 30 Hz ticks, at two game frames a tick (0.5 ticks
  per frame). It engages only when the ticks are 33.3 ms apart. The 30 ms timer
  grid under Low Power Mode does not lock, so with the timer fallback on nothing
  changes. Checked with synthetic ticks: 33.3 ms locks, 30 ms and 41.7 ms do not,
  16.7 ms locks at 1.
- Lab: trials of `audio · 768 · 4 ms`, the same with the worker presenting, and
  `auto · page frames` as the reference. Each trial stamps its own Low Power Mode
  and unlocked-rAF settings.
- Debug view: pacing, rate control, video delay (one extra frame of picture
  delay, to compare with the sound), and the lab.
- Tools: `web/research/cadence.html` flips the screen on a known schedule, and
  `web/scripts/screen-holds.mjs` measures the holds in a screen recording
  (`--levels` for black-and-white flips).

## Evidence, iPhone lab runs (20 s trials)

- Audio mode with the page presenter had the fewest underruns and the evenest
  frame gaps, with LPM on and off.
- The worker presenter's frame gaps were visibly uneven in both LPM settings.
- Unexplained: a few underruns in one LPM-off trial, which may be a single stall.
- Under LPM the page's draws follow the 4 ms timer's grid, not animation frames.
- The lab's on-screen series cannot judge LPM: the page samples too slowly.

## Evidence, screen recordings (iPhone, 60 fps capture)

Brightness-based hold analysis of the recordings. Mode and LPM state come from
the page label and the battery icon (yellow in LPM).

- **Recorder check:** slow flips (2 Hz and 10 Hz) resolve correctly, with no
  uneven holds.
- **Page frames under LPM** (`raf`, 30 Hz): mostly two-refresh holds, with a
  minority uneven.
- **Worker:** mostly one-refresh holds, but its rate beats against the 60 Hz
  screen, which shows as judder.
- **Timer grid under LPM** (`timer4`, a fresh page): the page reported 30 ms gaps,
  most on-screen holds were two refreshes, and a fair share were uneven. Some
  holds were four refreshes, which look like missed draws, and the recorder may
  miss some draws too, so this comparison is provisional.
- **Unexplained:** an unexpectedly fast timer gap in an LPM-on video. The battery
  icon was yellow, which points to LPM on, but the timer ran far faster than
  30 ms. It may be the page's state, or LPM may not have applied when that page
  loaded.

## Low Power Mode rate drop (observed, iPhone, 2026-10-18)

- With LPM on, page frames start at the 30 Hz rate, then drop to a slower rate
  after a while.
- The first drop came after a few hundred frames; later drops came sooner.
- A pinch or other touch restores 30 Hz. Screen recording also holds 30 Hz, so
  the slow state cannot be filmed on the iPhone.
- The lab trial whose gaps read as the slow rate ran with no touches, so it was
  in the slow state.
- Likely Safari throttling of animation frames after a period without input. Not
  confirmed from documentation.
- To check: the debug view's "page … Hz" reading during play with the touch
  controls, and again left untouched for 60 s.

## Platforms

- **iPhone:** audio mode with the page presenter is the best supported choice,
  with and without LPM. Latency is not measured.
- **iPad:** page frames are capped at 60 fps (unlocked rAF off). Audio mode has
  not been run on it.
- **Desktop and Android:** no measurements. The literature suggests audio-driven
  timing with dynamic rate control (RetroArch's approach), and that a 144 Hz
  display without VRR gives 2-and-3-refresh holds for 60 fps content. Neither is
  tested here.

## Open questions and next tests

1. **Recorder check at 30 Hz without LPM: done.** Page frames every second frame,
   unlocked rAF off, LPM off, showed mostly two-refresh holds, so the recorder is
   reliable at that rate and the LPM losses are real.
2. **Hybrid test (built: lab trial `audio · 768 frames · page frames only`):**
   under LPM, audio mode with the page frames driving the ticks and the timer
   fallback off. Check underruns (the audio ring does not depend on the ticks),
   and screen-record the result. If underruns stay near zero and the holds are
   mostly two-refresh, it becomes the default.
3. **Timer grid replication:** repeat `timer4` on a fresh page with LPM on, to
   settle the unexplained timer gap.
4. **Latency:** the click-to-photon test (camera or screen recording) and the
   iOS `baseLatency`, `outputLatency` and `expectedDisplayTime` readings.
5. **Desktop and iPad:** the lab and the timer suite, at the display's refresh
   rates.
6. **Background recovery:** `resume()` after backgrounding (open iOS bugs).
7. **Video frame callback path:** `cadence.html?mode=vfc` draws a canvas captured
   into a playing video, and counts `requestVideoFrameCallback` calls. Untested on
   device. A gap near 16.7 ms under Low Power Mode would be the first sign of a
   clock the cap does not reach. Gaps near 33 or 42 ms mean the same cap applies.
   **Result (user report, iPhone, LPM on):** autoplay is refused when the page
   loads with Low Power Mode on, but a click starts playback. After that the
   callbacks lock to 30 Hz and stay there. The video path is capped too. The gap
   figure has not been read from the label yet.

## Notes

- The lab's percentiles are upper bin edges, not exact values.
- The unlocked-rAF setting is WebKit's "Prefer Page Rendering Updates near 60fps"
  flag. The page cannot read it; the lab report records it, and frame gaps show
  it (8.3 ms on, 16.7 ms off at 60 Hz).
- The Opus review of the iPhone runs (reasoning only) raised points still
  unverified: WebKit may throttle canvas commits with rAF, and the silent frames
  in the first LPM-off trial may be one stall.
