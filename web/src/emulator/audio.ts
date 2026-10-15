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
 * On iOS the context must start inside a user gesture, and an `await` ends the
 * gesture, so `resume` starts the context before its first await.
 */
import workletUrl from "../audio/worklet.ts?worker&url";
import {
  PAGE_BUFFER_FRAMES,
  PORT_PREBUFFER_FRAMES,
  RING_PREBUFFER_FRAMES,
  SAMPLE_RATE,
} from "../audio/constants";
import {
  AudioRing,
  createPageAudioRing,
  createSharedAudioRing,
} from "../audio/ring";
import type { AudioEndpoint } from "./protocol";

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
  private context: AudioContext | null = null;
  private gain: GainNode | null = null;
  private node: AudioWorkletNode | null = null;
  private script: ScriptProcessorNode | null = null;
  /** The ring the ScriptProcessor route drains. */
  private pageRing: AudioRing | null = null;
  private endpoint: AudioEndpoint | null = null;
  private mutedValue = false;

  /**
   * Create the graph, or resume it if it exists. Must be called from a user
   * gesture on iOS.
   */
  async resume(): Promise<void> {
    if (this.context) {
      await this.context.resume();
      return;
    }

    const Ctor: typeof AudioContext | undefined =
      window.AudioContext ??
      (window as unknown as { webkitAudioContext?: typeof AudioContext })
        .webkitAudioContext;
    if (!Ctor) throw new Error("This browser has no Web Audio support");
    const context = new Ctor({ sampleRate: SAMPLE_RATE });
    const gain = context.createGain();
    gain.gain.value = this.mutedValue ? 0 : 1;
    gain.connect(context.destination);
    this.context = context;
    this.gain = gain;

    // Started before the first await: iOS honours the start only inside the
    // gesture's own handler.
    const starting = context.resume();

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
    if (this.context !== context) return;

    if (loaded) {
      this.startWorklet(context, gain);
    } else {
      this.startScriptProcessor(context, gain);
    }
    await starting;
  }

  private startWorklet(context: AudioContext, gain: GainNode): void {
    const ring = canShareMemory() ? createSharedAudioRing() : null;
    const node = new AudioWorkletNode(context, "emulator-audio", {
      outputChannelCount: [2],
      processorOptions: {
        prebuffer: ring ? RING_PREBUFFER_FRAMES : PORT_PREBUFFER_FRAMES,
        ring,
      },
    });
    node.connect(gain);
    this.node = node;
    this.endpoint = ring
      ? { kind: "sab", ring }
      : { kind: "port", port: node.port };
  }

  private startScriptProcessor(context: AudioContext, gain: GainNode): void {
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
    this.script = script;
    this.pageRing = ring;
    this.endpoint = { kind: "page" };
  }

  /**
   * Samples from the worker, on the `page` route. Interleaved stereo. Ignored
   * on the other routes, which have no page ring.
   */
  feed(samples: Float32Array): void {
    this.pageRing?.push(samples, samples.length / 2);
  }

  /**
   * The audio endpoint for the emulator worker. Given out once: the port can be
   * transferred only once, and the worker is started once per page.
   */
  takeEndpoint(): AudioEndpoint | null {
    const endpoint = this.endpoint;
    this.endpoint = null;
    return endpoint;
  }

  setMuted(muted: boolean): void {
    this.mutedValue = muted;
    if (this.gain && this.context) {
      // A short ramp rather than a jump avoids a click on mute and unmute.
      this.gain.gain.setTargetAtTime(
        muted ? 0 : 1,
        this.context.currentTime,
        0.015,
      );
    }
  }

  get muted(): boolean {
    return this.mutedValue;
  }

  /** Suspend the context. Called when the player pauses the game. */
  async suspend(): Promise<void> {
    await this.context?.suspend();
  }

  /** Tear down the graph. The context is closed, not just suspended. */
  async dispose(): Promise<void> {
    // Drop the references before awaiting close(), so a resume() still waiting
    // on addModule sees its context has been abandoned.
    const context = this.context;
    this.context = null;
    this.endpoint = null;
    this.node?.disconnect();
    this.node = null;
    if (this.script) {
      this.script.onaudioprocess = null;
      this.script.disconnect();
      this.script = null;
    }
    this.pageRing = null;
    this.gain?.disconnect();
    this.gain = null;
    await context?.close();
  }
}
