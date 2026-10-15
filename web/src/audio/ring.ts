/**
 * A single-producer, single-consumer ring of stereo frames in a
 * SharedArrayBuffer. The emulator worker writes, and the AudioWorklet reads.
 *
 * Both indices are monotonic 32-bit counters that wrap, so a full ring and an
 * empty one are told apart without a spare slot. `Atomics` orders each sample
 * write before the index that publishes it, so the reader never sees a
 * half-written frame.
 *
 * The header is six u32 words: the write and read counters, then counters the
 * reader keeps for diagnosis (underrun blocks, silent frames) and the writer
 * keeps for overflow (frames dropped because the ring was full).
 */
import { RING_FRAMES } from "./constants";

const HEADER_WORDS = 6;
const WRITE = 0;
const READ = 1;
const UNDERRUN_BLOCKS = 2;
const SILENT_FRAMES = 3;
const OVERFLOW_FRAMES = 4;

/** A ring sized for `RING_FRAMES` stereo frames. */
export function createAudioRing(): SharedArrayBuffer {
  return new SharedArrayBuffer(HEADER_WORDS * 4 + RING_FRAMES * 2 * 4);
}

export class AudioRing {
  private readonly head: Uint32Array;
  private readonly data: Float32Array;

  constructor(buffer: SharedArrayBuffer) {
    this.head = new Uint32Array(buffer, 0, HEADER_WORDS);
    this.data = new Float32Array(buffer, HEADER_WORDS * 4, RING_FRAMES * 2);
  }

  /** Frames queued and not yet read. */
  available(): number {
    return (
      (Atomics.load(this.head, WRITE) - Atomics.load(this.head, READ)) >>> 0
    );
  }

  /**
   * Producer: copy the first `frames` interleaved stereo frames of `samples`.
   * What does not fit is dropped from the end and counted, so the producer
   * never waits.
   */
  push(samples: Float32Array, frames: number): number {
    const write = Atomics.load(this.head, WRITE);
    const read = Atomics.load(this.head, READ);
    const free = RING_FRAMES - ((write - read) >>> 0);
    const n = Math.min(frames, free);
    for (let i = 0; i < n; i += 1) {
      const at = ((write + i) & (RING_FRAMES - 1)) * 2;
      this.data[at] = samples[i * 2] ?? 0;
      this.data[at + 1] = samples[i * 2 + 1] ?? 0;
    }
    if (n < frames) Atomics.add(this.head, OVERFLOW_FRAMES, frames - n);
    Atomics.store(this.head, WRITE, (write + n) >>> 0);
    return n;
  }

  /**
   * Consumer: fill `left` and `right` from the ring. Returns how many frames
   * were copied; the caller fills the rest with silence.
   */
  pull(left: Float32Array, right: Float32Array): number {
    const read = Atomics.load(this.head, READ);
    const write = Atomics.load(this.head, WRITE);
    const n = Math.min((write - read) >>> 0, left.length);
    for (let i = 0; i < n; i += 1) {
      const at = ((read + i) & (RING_FRAMES - 1)) * 2;
      left[i] = this.data[at] ?? 0;
      right[i] = this.data[at + 1] ?? 0;
    }
    Atomics.store(this.head, READ, (read + n) >>> 0);
    return n;
  }

  /** Consumer: record a block that had to be filled with silence. */
  reportUnderrun(silentFrames: number): void {
    Atomics.add(this.head, UNDERRUN_BLOCKS, 1);
    Atomics.add(this.head, SILENT_FRAMES, silentFrames);
  }
}
