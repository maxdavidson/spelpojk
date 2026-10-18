/**
 * Audio output: one AudioContext, fed by the emulator worker.
 *
 * There are three routes from the worker to the speaker. The controller picks
 * one once per context:
 *  - a SharedArrayBuffer ring read by an AudioWorklet, on a secure page that can
 *    share memory. Nothing on the main thread is in the path, so a long task
 *    cannot starve the speaker.
 *  - the AudioWorklet node's own MessagePort, on a secure page without shared
 *    memory. The worker takes the port by transfer and posts packets to it. The
 *    browser routes those messages through the audio stack, which a main-thread
 *    stall delays, so this route needs the longer prebuffer.
 *  - a ScriptProcessorNode, when there is no AudioWorklet: an insecure origin,
 *    or a browser without one. The worker posts packets to the page, which
 *    feeds the node. The node runs on the main thread, so it stutters under
 *    load, and it is deprecated. It is the only route an insecure origin has.
 *
 * On iOS the context may only start inside a user gesture. `unlock` therefore
 * has to be called synchronously from the tap, before any `await`. Nothing
 * waits for the context to run: iOS leaves its `resume()` promise pending until
 * a gesture arrives, so awaiting it would stall the game as well as the sound.
 */
import workletUrl from "../audio/worklet.ts?worker&url";
import {
  PAGE_BUFFER_FRAMES,
  PORT_PREBUFFER_FRAMES,
  AUDIO_FILL_TARGET_FRAMES,
  SAMPLE_RATE,
} from "../audio/constants";
import {
  AudioRing,
  createPageAudioRing,
  createSharedAudioRing,
} from "../audio/ring";
import type { AudioEndpoint } from "./protocol";

/** The context's state, or `none` before the first `unlock`. */
export type AudioState = AudioContextState | "none";

/** What the device reports about its output, for the debug view. */
export interface DeviceTiming {
  /** Base latency plus output latency, in milliseconds; null if the browser does not say. */
  readonly latencyMs: number | null;
  /** The device clock against the page clock, in parts per million; null until measured or when not believable. */
  readonly driftPpm: number | null;
  /** How fast the device's timestamps run against the page clock, in ppm; a check on the drift. */
  readonly timestampPpm: number | null;
  /** The raw rows behind the drift: [page time, device timestamp, device sample time]. */
  readonly samples: Array<readonly [number, number, number]>;
}

/** A real device clock is within a few hundred ppm; more than this is a reading gone wrong. */
const MAX_PLAUSIBLE_PPM = 1000;

/** Samples are a second apart; a longer gap means the page was frozen. */
const MAX_SAMPLE_GAP_MS = 2000;

/** The least-squares slope of ys against xs, or null when it cannot be fitted. */
function slope(xs: readonly number[], ys: readonly number[]): number | null {
  const n = xs.length;
  if (n < 2) {
    return null;
  }
  const mx = xs.reduce((a, b) => a + b, 0) / n;
  const my = ys.reduce((a, b) => a + b, 0) / n;
  let sxy = 0;
  let sxx = 0;
  for (let i = 0; i < n; i += 1) {
    sxy += ((xs[i] ?? 0) - mx) * ((ys[i] ?? 0) - my);
    sxx += ((xs[i] ?? 0) - mx) ** 2;
  }
  return sxx > 0 ? sxy / sxx : null;
}

/** Timing samples kept for the drift: one a second, so about a minute. */
const TIMING_SAMPLES = 60;
/** The span the drift needs before it is reported, in milliseconds. */
const DRIFT_SPAN_MS = 5000;

/**
 * Safari's Audio Session API, typed by hand: the DOM library does not describe
 * it. Only `type` is used.
 */
interface NavigatorWithSession extends Navigator {
  audioSession?: { type: string };
}

/**
 * Whether the worker and the worklet can share memory. SharedArrayBuffer needs
 * a secure context, and the browser exposes it only when the page is also
 * cross-origin isolated, so the constructor's presence is the test that
 * matters.
 */
function canShareMemory(): boolean {
  return window.isSecureContext && typeof SharedArrayBuffer !== "undefined";
}

export class AudioController {
  #context: AudioContext | null = null;
  #gain: GainNode | null = null;
  #node: AudioWorkletNode | null = null;
  #script: ScriptProcessorNode | null = null;
  /** The ring the ScriptProcessor route drains. */
  #pageRing: AudioRing | null = null;
  #endpoint: AudioEndpoint | null = null;
  /** Settles when the graph exists and `#endpoint` is set. Needs no gesture. */
  #graph: Promise<void> = Promise.resolve();
  #mutedValue = false;
  /** (page time, device timestamp, device sample time) from `sampleTiming`, oldest first. */
  #timing: Array<readonly [number, number, number]> = [];
  #listeners = new Set<(state: AudioState) => void>();

  /**
   * Create the graph on first use, and ask the context to run. Call it
   * synchronously inside a user gesture, before any `await`. Calling it again
   * only asks a suspended or interrupted context to run again.
   */
  unlock(): void {
    if (this.#context) {
      this.#start(this.#context);
      return;
    }

    const Ctor: typeof AudioContext | undefined =
      window.AudioContext ??
      (window as unknown as { webkitAudioContext?: typeof AudioContext })
        .webkitAudioContext;
    if (!Ctor) {
      this.#graph = Promise.reject(
        new Error("This browser has no Web Audio support"),
      );
      // Handled here, so the rejection is reported to whoever awaits `ready`
      // and not as an unhandled one.
      this.#graph.catch(() => undefined);
      return;
    }
    const context = new Ctor({ sampleRate: SAMPLE_RATE });
    const gain = context.createGain();
    gain.gain.value = this.#mutedValue ? 0 : 1;
    gain.connect(context.destination);
    context.onstatechange = () => this.#emit(context.state);
    this.#context = context;
    this.#gain = gain;

    // Web Audio defaults to the "ambient" session, which the silent switch
    // mutes. "playback" is what a media app uses, so a game is not silenced by
    // the switch. Browsers without the API keep their default.
    const session = (navigator as NavigatorWithSession).audioSession;
    if (session) {
      session.type = "playback";
    }

    this.#start(context);
    this.#graph = this.#build(context, gain);
    this.#emit(context.state);
  }

  /**
   * Settles once the audio graph exists and the worker has an endpoint. It does
   * not wait for the context to be running.
   */
  ready(): Promise<void> {
    return this.#graph;
  }

  /** The rate the context runs at, which the core makes its samples at. */
  get sampleRate(): number {
    return this.#context?.sampleRate ?? SAMPLE_RATE;
  }

  /**
   * Take one timing sample from the device: the sample it is playing, and its
   * timestamps, with when they were read on the page clock. Called about once a
   * second while the sound runs.
   */
  sampleTiming(): void {
    const context = this.#context;
    if (!context || context.state !== "running") {
      this.#timing.length = 0;
      return;
    }
    const now = performance.now();
    const { contextTime = 0, performanceTime = 0 } =
      context.getOutputTimestamp();
    if (contextTime === 0 || performanceTime === 0) {
      return;
    }
    // A gap this long means the page was frozen. Samples either side of it do not
    // belong to one clock run, so the window starts again after it.
    const last = this.#timing.at(-1);
    if (last && now - last[0] > MAX_SAMPLE_GAP_MS) {
      this.#timing.length = 0;
    }
    this.#timing.push([now, performanceTime, contextTime]);
    if (this.#timing.length > TIMING_SAMPLES) {
      this.#timing.shift();
    }
  }

  /**
   * The device's reported latency, and its clock's drift from the page clock. The
   * drift is only reported when the device's timestamps run at the page's rate,
   * and the drift itself is plausible; otherwise it is null, not a wrong number.
   */
  get deviceTiming(): DeviceTiming {
    const context = this.#context;
    const latencyMs =
      context && context.outputLatency !== undefined
        ? ((context.baseLatency ?? 0) + (context.outputLatency ?? 0)) * 1000
        : null;
    const timing = this.#timing;
    const span = (timing.at(-1)?.[0] ?? 0) - (timing[0]?.[0] ?? 0);
    if (span < DRIFT_SPAN_MS) {
      return {
        latencyMs,
        driftPpm: null,
        timestampPpm: null,
        samples: timing.slice(),
      };
    }
    const page = timing.map(([now]) => now);
    const stamps = timing.map(([, performanceTime]) => performanceTime);
    const device = timing.map(([, , contextTime]) => contextTime * 1000);
    const timestampSlope = slope(page, stamps);
    const driftSlope = slope(stamps, device);
    const timestampPpm =
      timestampSlope === null ? null : (timestampSlope - 1) * 1e6;
    const driftPpm = driftSlope === null ? null : (driftSlope - 1) * 1e6;
    const trusted =
      timestampPpm !== null &&
      Math.abs(timestampPpm) <= MAX_PLAUSIBLE_PPM &&
      driftPpm !== null &&
      Math.abs(driftPpm) <= MAX_PLAUSIBLE_PPM;
    return {
      latencyMs,
      timestampPpm: timestampPpm === null ? null : Math.round(timestampPpm),
      driftPpm: trusted ? Math.round(driftPpm) : null,
      samples: timing.slice(),
    };
  }

  /** The current state of the context. */
  get state(): AudioState {
    return this.#context?.state ?? "none";
  }

  /** Subscribe to state changes. Returns an unsubscribe function. */
  onStateChange(listener: (state: AudioState) => void): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  /** Ask a context to run. Its promise is left pending on purpose (see above). */
  #start(context: AudioContext): void {
    if (context.state === "running") {
      return;
    }
    context.resume().catch((error: unknown) => {
      console.warn("audio context did not start", error);
    });
  }

  async #build(context: AudioContext, gain: GainNode): Promise<void> {
    // AudioWorklet exists only in a secure context. A worklet that is present
    // but cannot load (a blocked module URL, say) falls back the same way, with
    // a warning, rather than stopping the game.
    const worklet = window.isSecureContext ? context.audioWorklet : undefined;
    let loaded = false;
    if (worklet) {
      try {
        await worklet.addModule(workletUrl);
        loaded = true;
      } catch (error) {
        console.warn("audio worklet unavailable, using ScriptProcessor", error);
      }
    }
    // dispose() may have run while the module was loading.
    if (this.#context !== context) {
      return;
    }

    if (loaded) {
      this.#startWorklet(context, gain);
    } else {
      this.#startScriptProcessor(context, gain);
    }
  }

  #startWorklet(context: AudioContext, gain: GainNode): void {
    const ring = canShareMemory() ? createSharedAudioRing() : null;
    const node = new AudioWorkletNode(context, "emulator-audio", {
      outputChannelCount: [2],
      processorOptions: {
        prebuffer: ring ? AUDIO_FILL_TARGET_FRAMES : PORT_PREBUFFER_FRAMES,
        ring,
      },
    });
    node.connect(gain);
    this.#node = node;
    this.#endpoint = ring
      ? { kind: "sab", ring }
      : { kind: "port", port: node.port };
  }

  #startScriptProcessor(context: AudioContext, gain: GainNode): void {
    const ring = new AudioRing(createPageAudioRing());
    const script = context.createScriptProcessor(PAGE_BUFFER_FRAMES, 0, 2);
    script.onaudioprocess = (event) => {
      const out = event.outputBuffer;
      const left = out.getChannelData(0);
      const right = out.getChannelData(1);
      const got = ring.pull(left, right);
      if (got < left.length) {
        left.fill(0, got);
        right.fill(0, got);
        ring.reportUnderrun(left.length - got);
      }
    };
    script.connect(gain);
    this.#script = script;
    this.#pageRing = ring;
    this.#endpoint = { kind: "page" };
  }

  /**
   * Samples from the worker, on the `page` route. Interleaved stereo. Ignored
   * on the other routes, which have no page ring.
   */
  feed(samples: Float32Array): void {
    this.#pageRing?.push(samples, samples.length / 2);
  }

  /**
   * The audio endpoint for the emulator worker. Given out once: the port can be
   * transferred only once, and the worker is started once per page.
   */
  takeEndpoint(): AudioEndpoint | null {
    const endpoint = this.#endpoint;
    this.#endpoint = null;
    return endpoint;
  }

  setMuted(muted: boolean): void {
    this.#mutedValue = muted;
    if (this.#gain && this.#context) {
      // A short ramp rather than a jump avoids a click on mute and unmute.
      this.#gain.gain.setTargetAtTime(
        muted ? 0 : 1,
        this.#context.currentTime,
        0.015,
      );
    }
  }

  get muted(): boolean {
    return this.#mutedValue;
  }

  /** Suspend the context. Called when the player pauses the game. */
  async suspend(): Promise<void> {
    await this.#context?.suspend();
  }

  #emit(state: AudioState): void {
    for (const listener of this.#listeners) {
      listener(state);
    }
  }

  /** Tear down the graph. The context is closed, not just suspended. */
  async dispose(): Promise<void> {
    // Drop the references before awaiting close(), so a build still waiting on
    // addModule sees its context has been abandoned.
    const context = this.#context;
    this.#context = null;
    this.#endpoint = null;
    if (context) {
      context.onstatechange = null;
    }
    this.#node?.disconnect();
    this.#node = null;
    if (this.#script) {
      this.#script.onaudioprocess = null;
      this.#script.disconnect();
      this.#script = null;
    }
    this.#pageRing = null;
    this.#gain?.disconnect();
    this.#gain = null;
    await context?.close();
  }
}
