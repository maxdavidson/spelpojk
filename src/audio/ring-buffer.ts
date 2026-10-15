/**
 * A single-producer/single-consumer ring of stereo frames.
 *
 * Shared by the two audio paths because both need the same thing: a place to
 * put samples between the emulator's ticks and the speaker's callbacks. Neither
 * side blocks. The producer's push drops what does not fit, and the consumer's
 * pull fills whatever it lacks with silence.
 *
 * A ring rather than a plain array of "latest block" because the two block
 * sizes are not aligned: the core emits ~738 frames per emulated tick, while a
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
   * Copy in up to `count` frames, as many as the free space allows. The frames
   * that do not fit are dropped from the end of the block: the ring keeps the
   * audio already queued, and the producer never waits.
   */
  push(left: Float32Array, right: Float32Array, count: number): void {
    const n = Math.min(count, RING_FRAMES - this.available);
    for (let i = 0; i < n; i += 1) {
      const o = this.writeIndex * 2;
      this.buffer[o] = left[i] ?? 0;
      this.buffer[o + 1] = right[i] ?? 0;
      this.writeIndex = (this.writeIndex + 1) % RING_FRAMES;
    }
    this.available += n;
  }

  /**
   * Copy out up to `count` frames. Whatever the ring lacks is filled with
   * silence, so a consumer expecting a fixed block size gets a continuous
   * stream rather than whatever happened to be buffered.
   */
  pull(outL: Float32Array, outR: Float32Array, count: number): void {
    const n = Math.min(count, this.available);
    for (let i = 0; i < n; i += 1) {
      const o = this.readIndex * 2;
      outL[i] = this.buffer[o] ?? 0;
      outR[i] = this.buffer[o + 1] ?? 0;
      this.readIndex = (this.readIndex + 1) % RING_FRAMES;
    }
    this.available -= n;
    outL.fill(0, n, count);
    outR.fill(0, n, count);
  }
}
