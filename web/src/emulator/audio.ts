/**
 * Audio output for the emulator.
 *
 * The core mixes stereo `i16` at 44.1 kHz, one frame of emulation yielding
 * roughly 735 stereo samples. The browser wants a continuous stream, so the
 * two sides meet at a ring buffer — drained by an AudioWorklet where one is
 * available, and by a `ScriptProcessorNode` where it is not.
 *
 * The worklet is preferred: `ScriptProcessorNode` runs its callback on the
 * main thread, so a GC pause or a long frame stutters the audio, and it is
 * deprecated. It is not optional, though, because iOS Safari does not
 * reliably expose `audioWorklet` — the property arrived in 14.5, and caniuse
 * has no iOS 27 entry at all while reporting it undefined in the field. So
 * the feature is *detected*, never assumed: a missing property, or an
 * `addModule` that rejects, demotes to the fallback rather than throwing.
 *
 * Both paths share one `RingBuffer` (see `ring-buffer.ts`) because the two
 * rates are unaligned: the core emits ~735 frames per emulated frame while a
 * 4096-sample callback wants 4096, so keeping only the newest block would
 * fill most of every callback with silence.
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

export { RING_FRAMES };

export class AudioController implements AudioSink {
  /** Scratch `i16` planes (L,R interleaved) the core copies into. */
  readonly buffer: Int16Array;

  constructor() {
    this.buffer = new Int16Array(RING_FRAMES * 2);
  }

  private context: AudioContext | null = null;
  private worklet: AudioWorkletNode | null = null;
  private scriptNode: ScriptProcessorNode | null = null;
  /** Ring for the ScriptProcessor fallback, drained by its audio callback. */
  private readonly ring = new RingBuffer();
  /** Left/right planes widened to f32, posted to the worklet. */
  private left = new Float32Array(RING_FRAMES);
  private right = new Float32Array(RING_FRAMES);
  private gain: GainNode | null = null;
  private mutedValue = false;

  get ready(): boolean {
    return this.context !== null;
  }

  get sampleRate(): number {
    return this.context?.sampleRate ?? SAMPLE_RATE;
  }

  /**
   * Create the graph, or start it if it already exists.
   *
   * Must be called from a user-gesture handler on iOS, which will not start an
   * AudioContext otherwise.
   *
   * The `resume()` on the *creation* path is the part that is easy to miss and
   * was missing: a freshly constructed AudioContext starts life suspended, and
   * only Safari enforces that, so a first ROM load produced silence while the
   * second (with a context already built) played fine. Both paths have to end
   * with a resume, not just the one where a context already exists.
   *
   * It is issued *before* `addModule` is awaited, because the await yields to
   * the event loop and a context left suspended across that is exactly the
   * state Safari will not leave on its own.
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
      this.context = new Ctor({ sampleRate: SAMPLE_RATE });
      this.gain = this.context.createGain();
      this.gain.gain.value = this.mutedValue ? 0 : 1;
      this.gain.connect(this.context.destination);

      const starting = this.context.resume();

      // The worklet is preferred but not assumed. iOS Safari exposes
      // `audioWorklet` only from 14.5, and caniuse has no data for it on
      // iOS 27 at all — reading the property unguarded turned that into a
      // hard crash ("undefined is not an object") instead of a degraded
      // path. Check before dereferencing, and fall back rather than die.
      const worklet = this.context.audioWorklet;
      if (worklet) {
        try {
          await worklet.addModule(workletUrl);
          this.worklet = new AudioWorkletNode(this.context, "emulator-audio", {
            outputChannelCount: [2],
          });
          this.worklet.connect(this.gain);
          await starting;
          return;
        } catch (error) {
          // A worklet that exists but fails to load (older WebKit rejecting
          // the processor's class syntax, for one) is worth reporting, but
          // not worth dying for — there is still output to be had below.
          console.warn("audio worklet unavailable, using fallback", error);
          this.worklet = null;
        }
      }

      // Fallback: `ScriptProcessorNode` on the main thread. It is deprecated
      // and stutters under load, but it is the only thing pre-14.5 iOS has,
      // and it shares the same ring buffer the worklet does — the two rates
      // are unaligned (see `ring-buffer.ts`), so "keep the newest block"
      // would fill most of every callback with silence.
      this.scriptNode = this.context.createScriptProcessor(4096, 0, 2);
      this.scriptNode.onaudioprocess = (event) => {
        const output = event.outputBuffer;
        this.ring.pull(output.getChannelData(0), output.getChannelData(1), output.length);
      };
      this.scriptNode.connect(this.gain);
      await starting;
      return;
    }
    await this.context.resume();
  }

  /**
   * Take the stereo frames the core has mixed and hand them to the worklet.
   *
   * Called once per emulated frame with whatever the APU produced, roughly
   * 735 stereo samples. Returning fewer than offered keeps the surplus in the
   * core rather than dropping it.
   *
   * Returns how many frames were accepted, which the core passes back to
   * `Engine::consume_audio` — only the frames actually consumed.
   */
  commit(frames: number): void {
    if (!this.context) return;
    const count = Math.min(frames, RING_FRAMES);
    if (count === 0) return;

    // i16 -> f32 in [-1, 1]. Dividing by 32768 keeps the symmetry: -32768
    // maps to -1.0 rather than to -0.99997.
    for (let i = 0; i < count; i += 1) {
      this.left[i] = (this.buffer[i * 2] ?? 0) / 32768;
      this.right[i] = (this.buffer[i * 2 + 1] ?? 0) / 32768;
    }

    if (this.worklet) {
      // `slice` copies, which is the price of crossing the thread boundary
      // with a postMessage. The frames are small enough that it is cheaper
      // than a SharedArrayBuffer's coordination.
      this.worklet.port.postMessage({
        left: this.left.slice(0, count),
        right: this.right.slice(0, count),
      });
      return;
    }

    // Fallback path: queue into the ring the audio callback drains. Copying
    // rather than handing over the scratch planes matters, because the next
    // `commit` overwrites them before this block has been played.
    if (this.scriptNode) {
      this.ring.push(
        this.left.slice(0, count),
        this.right.slice(0, count),
        count,
      );
    }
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

  /** Suspend the context (called when the tab is hidden or the game pauses). */
  async suspend(): Promise<void> {
    await this.context?.suspend();
  }

  /** Tear down the graph. The context is closed, not just suspended. */
  async dispose(): Promise<void> {
    this.worklet?.disconnect();
    if (this.scriptNode) {
      this.scriptNode.onaudioprocess = null;
      this.scriptNode.disconnect();
    }
    this.gain?.disconnect();
    await this.context?.close();
    this.context = null;
    this.worklet = null;
    this.scriptNode = null;
    this.gain = null;
  }
}
