/**
 * Audio output for the emulator.
 *
 * The core mixes stereo `i16` at 44.1 kHz; one emulated frame yields roughly
 * 738 stereo samples. The browser wants a continuous stream, so the two sides
 * meet at a ring buffer — drained by an AudioWorklet where one is available,
 * and by a `ScriptProcessorNode` where it is not.
 *
 * The worklet is preferred: `ScriptProcessorNode` runs its callback on the
 * main thread, so a GC pause or a long frame stutters the audio, and the node
 * is deprecated. The fallback stays for the case where the worklet cannot be
 * loaded. The feature is *detected*, never assumed: a missing property, or an
 * `addModule` that rejects, demotes to the fallback rather than throwing. The
 * build targets ES2022, so the browsers that run it already expose
 * `audioWorklet`; in practice the fallback covers a worklet script that is
 * blocked, for example by a content security policy.
 *
 * Both paths share one `RingBuffer` (see `ring-buffer.ts`) because the two
 * block sizes are unaligned: the core emits ~738 frames per emulated frame
 * while a 4096-sample callback wants 4096, so keeping only the newest block
 * would fill most of every callback with silence.
 *
 * The worklet's source is loaded from a real file — `?worker&url` makes Vite
 * emit it as an asset and hand back its URL — rather than from a `Blob` built
 * out of a template string. See the note at the top of `worklet.ts`.
 */

import type { AudioSink } from "../emulator/Emulator";
// Vite rewrites this into the URL of the bundled worklet asset.
import workletUrl from "../audio/worklet.ts?worker&url";
import { RING_FRAMES, SAMPLE_RATE } from "../audio/constants";
import { RingBuffer } from "../audio/ring-buffer";

/**
 * i16 -> f32 scale. Dividing by 32768 keeps the symmetry: -32768 maps to -1.0
 * rather than to -0.99997. The factor is a power of two, so multiplying by it
 * gives the same bits as dividing, and costs less per sample.
 */
const I16_TO_F32 = 1 / 32768;

export class AudioController implements AudioSink {
  /** Interleaved L/R `i16` samples the core copies into. */
  readonly buffer: Int16Array;

  constructor() {
    this.buffer = new Int16Array(RING_FRAMES * 2);
  }

  private context: AudioContext | null = null;
  private worklet: AudioWorkletNode | null = null;
  private scriptNode: ScriptProcessorNode | null = null;
  /** Ring for the ScriptProcessor fallback, drained by its audio callback. */
  private readonly ring = new RingBuffer();
  private gain: GainNode | null = null;
  private mutedValue = false;

  /**
   * Create the graph, or start it if it already exists.
   *
   * Must be called from a user-gesture handler on iOS, which will not start an
   * AudioContext otherwise.
   *
   * Both paths end with the context running. A new context may start
   * suspended, so the creation path resumes it as well as the path where a
   * context already exists. The call is made before `addModule` is awaited:
   * iOS only honours it inside the gesture's own handler, and an await moves
   * it out of that.
   */
  async resume(): Promise<void> {
    if (!this.context) {
      const Ctor: typeof AudioContext =
        window.AudioContext ??
        (window as unknown as { webkitAudioContext: typeof AudioContext })
          .webkitAudioContext;
      if (!Ctor) {
        throw new Error("This browser has no Web Audio support");
      }
      const context = new Ctor({ sampleRate: SAMPLE_RATE });
      const gain = context.createGain();
      gain.gain.value = this.mutedValue ? 0 : 1;
      gain.connect(context.destination);
      this.context = context;
      this.gain = gain;

      const starting = context.resume();

      // The worklet is preferred but not assumed. Some engines do not expose
      // `audioWorklet` at all, and reading it unguarded would throw rather than
      // degrade. Check before dereferencing, and fall back rather than die.
      let node: AudioWorkletNode | null = null;
      const worklet = context.audioWorklet;
      if (worklet) {
        try {
          await worklet.addModule(workletUrl);
          // dispose() may have run while the module was loading.
          if (this.context !== context) return;
          node = new AudioWorkletNode(context, "emulator-audio", {
            outputChannelCount: [2],
          });
          node.connect(gain);
        } catch (error) {
          if (this.context !== context) return;
          // A worklet that exists but fails to load (a blocked module URL, or
          // a processor the engine cannot parse) is worth reporting, but not
          // worth dying for: there is still output to be had below.
          console.warn("audio worklet unavailable, using fallback", error);
        }
      }
      this.worklet = node;

      if (!node) {
        // Fallback: `ScriptProcessorNode` on the main thread. It is deprecated
        // and stutters under load, but it needs nothing beyond the basic Web
        // Audio graph, and it drains the same ring buffer the worklet does.
        const scriptNode = context.createScriptProcessor(4096, 0, 2);
        scriptNode.onaudioprocess = (event) => {
          const output = event.outputBuffer;
          this.ring.pull(
            output.getChannelData(0),
            output.getChannelData(1),
            output.length,
          );
        };
        scriptNode.connect(gain);
        this.scriptNode = scriptNode;
      }
      await starting;
      return;
    }
    await this.context.resume();
  }

  /**
   * Take the stereo frames the core has mixed and hand them to the audio path.
   *
   * Called once per emulated tick with whatever the APU produced, roughly 738
   * stereo frames. The ring has room for a limited amount, and anything past
   * that is dropped from the end of the block. The emulator consumes the whole
   * block either way, so the core is never asked to hold samples back.
   */
  commit(frames: number): void {
    if (!this.worklet && !this.scriptNode) return;
    const count = Math.min(frames, RING_FRAMES);
    if (count === 0) return;

    // Fresh planes for every call. The worklet takes them by transfer, so the
    // thread boundary copies nothing; the fallback copies them into its ring.
    const left = new Float32Array(count);
    const right = new Float32Array(count);
    for (let i = 0; i < count; i += 1) {
      left[i] = (this.buffer[i * 2] ?? 0) * I16_TO_F32;
      right[i] = (this.buffer[i * 2 + 1] ?? 0) * I16_TO_F32;
    }

    if (this.worklet) {
      const transfer = [left.buffer, right.buffer];
      this.worklet.port.postMessage({ left, right }, transfer);
      return;
    }
    this.ring.push(left, right, count);
  }

  setMuted(muted: boolean): void {
    this.mutedValue = muted;
    if (this.gain && this.context) {
      // A short ramp rather than a jump avoids a click on mute/unmute.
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
    // Drop the references before awaiting close(), so that a resume() still
    // waiting on addModule sees its context has been abandoned.
    const context = this.context;
    this.context = null;
    this.worklet?.disconnect();
    this.worklet = null;
    if (this.scriptNode) {
      this.scriptNode.onaudioprocess = null;
      this.scriptNode.disconnect();
      this.scriptNode = null;
    }
    this.gain?.disconnect();
    this.gain = null;
    await context?.close();
  }
}
