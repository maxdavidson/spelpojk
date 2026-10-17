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

const RING_BYTES = HEADER_WORDS * 4 + RING_FRAMES * 2 * 4;

/** A ring in shared memory, for the worker and the worklet. */
export function createSharedAudioRing(): SharedArrayBuffer {
  return new SharedArrayBuffer(RING_BYTES);
}

/**
 * A ring on the page, for the ScriptProcessor route. Nothing else reads it, so
 * it needs no shared memory.
 */
export function createPageAudioRing(): ArrayBuffer {
  return new ArrayBuffer(RING_BYTES);
}

export class AudioRing {
  readonly #head: Uint32Array;
  readonly #data: Float32Array;

  constructor(buffer: ArrayBufferLike) {
    this.#head = new Uint32Array(buffer, 0, HEADER_WORDS);
    this.#data = new Float32Array(buffer, HEADER_WORDS * 4, RING_FRAMES * 2);
  }

  /** Counters the worklet and the writer keep, for the debug view. */
  diagnostics(): {
    underrunBlocks: number;
    silentFrames: number;
    overflowFrames: number;
  } {
    return {
      underrunBlocks: Atomics.load(this.#head, UNDERRUN_BLOCKS),
      silentFrames: Atomics.load(this.#head, SILENT_FRAMES),
      overflowFrames: Atomics.load(this.#head, OVERFLOW_FRAMES),
    };
  }

  /** Frames queued and not yet read. */
  available(): number {
    return (
      (Atomics.load(this.#head, WRITE) - Atomics.load(this.#head, READ)) >>> 0
    );
  }

  /**
   * Producer: copy the first `frames` interleaved stereo frames of `samples`
   * (`frames` must not exceed `samples.length / 2`). What does not fit is
   * dropped from the end and counted, so the producer never waits.
   *
   * The copy is `set`, one call per contiguous run. The ring wraps at most once
   * per push, so there are at most two calls.
   */
  push(samples: Float32Array, frames: number): number {
    const write = Atomics.load(this.#head, WRITE);
    const read = Atomics.load(this.#head, READ);
    const n = Math.min(frames, RING_FRAMES - ((write - read) >>> 0));
    const slot = write & (RING_FRAMES - 1);
    const untilWrap = Math.min(n, RING_FRAMES - slot);
    this.#data.set(samples.subarray(0, untilWrap * 2), slot * 2);
    if (n > untilWrap) {
      this.#data.set(samples.subarray(untilWrap * 2, n * 2), 0);
    }
    if (n < frames) {
      Atomics.add(this.#head, OVERFLOW_FRAMES, frames - n);
    }
    Atomics.store(this.#head, WRITE, (write + n) >>> 0);
    return n;
  }

  /**
   * Consumer: fill `left` and `right` from the ring. Returns how many frames
   * were copied; the caller fills the rest with silence.
   *
   * This is a loop rather than `set`. It runs on the audio thread, where
   * `subarray` would allocate a view per call, and for a render quantum of 128
   * frames the loop is as fast.
   */
  pull(left: Float32Array, right: Float32Array): number {
    const read = Atomics.load(this.#head, READ);
    const write = Atomics.load(this.#head, WRITE);
    const n = Math.min((write - read) >>> 0, left.length);
    for (let i = 0; i < n; i += 1) {
      const at = ((read + i) & (RING_FRAMES - 1)) * 2;
      left[i] = this.#data[at] ?? 0;
      right[i] = this.#data[at + 1] ?? 0;
    }
    Atomics.store(this.#head, READ, (read + n) >>> 0);
    return n;
  }

  /**
   * Producer: the frames read so far, as a counter that wraps. It stops moving
   * while the reader is stopped, which is how the producer tells.
   */
  consumed(): number {
    return Atomics.load(this.#head, READ);
  }

  /** Consumer: drop the oldest `frames` queued frames without playing them. */
  discard(frames: number): void {
    const read = Atomics.load(this.#head, READ);
    Atomics.store(this.#head, READ, (read + frames) >>> 0);
  }

  /** Consumer: record a block that had to be filled with silence. */
  reportUnderrun(silentFrames: number): void {
    Atomics.add(this.#head, UNDERRUN_BLOCKS, 1);
    Atomics.add(this.#head, SILENT_FRAMES, silentFrames);
  }
}
