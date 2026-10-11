/**
 * A single-producer/single-consumer ring of stereo frames.
 *
 * Shared by the two audio paths because both of them need the same thing: a
 * place to put samples faster than the speaker consumes them, without
 * dropping any. Producers push, the audio callback pulls, and the counts
 * decide which one waits.
 *
 * A ring rather than a plain array of "latest block" because the two rates are
 * not aligned: the core emits ~735 frames per emulated frame, while a
 * `ScriptProcessorNode` block wants 4096 at a time. Keeping only the newest
 * block would leave ~3360 samples of every callback as silence.
 */

import { RING_FRAMES } from "./constants";

export class RingBuffer {
  private readonly buffer = new Float32Array(RING_FRAMES * 2);
  private writeIndex = 0;
  private readIndex = 0;
  private available = 0;

  /**
   * Copy up to `count` frames in. Returns how many were accepted, which is
   * fewer than `count` only when the ring is full — a caller that wants to
   * keep the surplus passes the remainder again later.
   */
  push(left: Float32Array, right: Float32Array, count: number): number {
    let i = 0;
    for (; i < count; i += 1) {
      if (this.available >= RING_FRAMES) break;
      const o = this.writeIndex * 2;
      this.buffer[o] = left[i] ?? 0;
      this.buffer[o + 1] = right[i] ?? 0;
      this.writeIndex = (this.writeIndex + 1) % RING_FRAMES;
      this.available += 1;
    }
    return i;
  }

  /**
   * Copy up to `count` frames out and drop the rest with silence, so a
   * consumer expecting a fixed block size gets a continuous stream rather
   * than whatever happened to be buffered.
   */
  pull(outL: Float32Array, outR: Float32Array, count: number): number {
    const n = Math.min(count, this.available);
    for (let i = 0; i < n; i += 1) {
      const o = this.readIndex * 2;
      outL[i] = this.buffer[o] ?? 0;
      outR[i] = this.buffer[o + 1] ?? 0;
      this.readIndex = (this.readIndex + 1) % RING_FRAMES;
    }
    this.available -= n;
    for (let i = n; i < count; i += 1) {
      outL[i] = 0;
      outR[i] = 0;
    }
    return n;
  }
}
