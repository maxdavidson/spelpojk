/**
 * Audio output: one AudioContext and one AudioWorkletNode, fed by the emulator
 * worker.
 *
 * The worker needs a way to reach the worklet, and the controller picks one
 * once per context:
 *  - a SharedArrayBuffer ring, when the page is cross-origin isolated. Nothing
 *    on the main thread is in the path, so a long task cannot starve the speaker.
 *  - the node's own MessagePort, when SharedArrayBuffer is not available. The
 *    worker takes the port by transfer and posts packets to it. The browser
 *    routes those messages through the audio stack, which a main-thread stall
 *    delays, so this path needs the longer prebuffer.
 *
 * There is no ScriptProcessorNode fallback: it runs on the main thread, so the
 * worker could not feed it. AudioWorklet is required.
 *
 * On iOS the context must start inside a user gesture, and an `await` ends the
 * gesture, so `resume` starts the context before its first await.
 */
import workletUrl from "../audio/worklet.ts?worker&url";
import {
  PORT_PREBUFFER_FRAMES,
  RING_PREBUFFER_FRAMES,
  SAMPLE_RATE,
} from "../audio/constants";
import { createAudioRing } from "../audio/ring";
import type { AudioEndpoint } from "./protocol";

/**
 * Whether the worker and the worklet can share memory. SharedArrayBuffer needs
 * a secure context, and the browser exposes it only when the page is also
 * cross-origin isolated, so the constructor's presence is the test that
 * matters. Insecure pages take the port path, though AudioWorklet itself needs
 * a secure context; see `resume`.
 */
function canShareMemory(): boolean {
  return window.isSecureContext && typeof SharedArrayBuffer !== "undefined";
}

export class AudioController {
  private context: AudioContext | null = null;
  private gain: GainNode | null = null;
  private node: AudioWorkletNode | null = null;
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
    if (!context.audioWorklet) {
      throw new Error(
        window.isSecureContext
          ? "This browser has no AudioWorklet support"
          : "Audio needs a secure context: serve the page over HTTPS or from localhost",
      );
    }
    const gain = context.createGain();
    gain.gain.value = this.mutedValue ? 0 : 1;
    gain.connect(context.destination);
    this.context = context;
    this.gain = gain;

    // Started before the first await: iOS honours the start only inside the
    // gesture's own handler.
    const starting = context.resume();
    await context.audioWorklet.addModule(workletUrl);
    // dispose() may have run while the module was loading.
    if (this.context !== context) return;

    const ring = canShareMemory() ? createAudioRing() : null;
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
    await starting;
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
    this.gain?.disconnect();
    this.gain = null;
    await context?.close();
  }
}
