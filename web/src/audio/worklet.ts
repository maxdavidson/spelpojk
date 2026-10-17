/**
 * The AudioWorklet processor: the thread that feeds the speakers.
 *
 * It reads from one of two sources, chosen by the options the controller
 * passes when it creates the node:
 *  - a SharedArrayBuffer ring (`processorOptions.ring`), which the emulator
 *    worker writes directly;
 *  - the port, when there is no ring: the worker posts sample packets to it.
 *
 * Loaded by `AudioWorklet.addModule` from a file Vite emits, not from a `Blob`,
 * so the ring code is the same module the controller and the worker use.
 *
 * Runs in an `AudioWorkletGlobalScope`: no `window`, no DOM, no `AudioContext`.
 */

import { MAX_QUEUED_FRAMES } from "./constants";
import { AudioRing } from "./ring";

/**
 * The worklet's own globals. `AudioWorkletProcessor` and `registerProcessor`
 * exist only inside an `AudioWorkletGlobalScope`, which TypeScript's DOM lib
 * does not describe, so they are declared here.
 */
declare class AudioWorkletProcessor {
  readonly port: MessagePort;
}
declare function registerProcessor(
  name: string,
  ctor: new (options: SinkNodeOptions) => AudioWorkletProcessor,
): void;

/** What the controller passes through `processorOptions`. */
interface SinkOptions {
  /** Frames to queue before playback starts. */
  prebuffer: number;
  /** The ring to read from, or null for the port transport. */
  ring: SharedArrayBuffer | null;
}

/** The constructor options the browser gives the processor. */
interface SinkNodeOptions {
  processorOptions?: SinkOptions;
}

/** A packet on the port transport: interleaved stereo samples. */
interface AudioPacket {
  samples: Float32Array;
}

class EmulatorProcessor extends AudioWorkletProcessor {
  readonly #ring: AudioRing | null;
  readonly #prebuffer: number;
  #started = false;
  /** Port transport: packets waiting to be played. */
  readonly #queue: Float32Array[] = [];
  /** Port transport: frames already played from `queue[0]`. */
  #offset = 0;
  /** Port transport: frames queued and not yet played. */
  #queued = 0;

  constructor(options: SinkNodeOptions) {
    super();
    const sink = options.processorOptions;
    this.#prebuffer = sink?.prebuffer ?? 0;
    this.#ring = sink?.ring ? new AudioRing(sink.ring) : null;
    if (!this.#ring) {
      this.port.onmessage = (event: MessageEvent<AudioPacket>) => {
        this.#queue.push(event.data.samples);
        this.#queued += event.data.samples.length / 2;
        // As on the ring: past the cap, the oldest audio goes, down to the prebuffer.
        if (this.#queued > MAX_QUEUED_FRAMES) {
          this.#dropTo(this.#prebuffer);
        }
      };
    }
  }

  process(_inputs: Float32Array[][], outputs: Float32Array[][]): boolean {
    const outL = outputs[0]?.[0];
    const outR = outputs[0]?.[1];
    if (!outL || !outR) {
      return true;
    }
    // A context that was stopped comes back with the sound it missed. Past the
    // cap, the oldest of it is dropped down to the prebuffer, so the picture and
    // the sound stay together from the first block.
    const queued = this.#ring ? this.#ring.available() : 0;
    if (queued > MAX_QUEUED_FRAMES) {
      this.#ring?.discard(queued - this.#prebuffer);
    }

    const available = this.#ring ? this.#ring.available() : this.#queued;
    if (!this.#started) {
      if (available < this.#prebuffer) {
        return true;
      }
      this.#started = true;
    }

    const got = this.#ring
      ? this.#ring.pull(outL, outR)
      : this.#pullQueue(outL, outR);
    if (got < outL.length) {
      for (let i = got; i < outL.length; i += 1) {
        outL[i] = 0;
        outR[i] = 0;
      }
      this.#ring?.reportUnderrun(outL.length - got);
    }
    // Returning true keeps the node alive so the graph is not torn down.
    return true;
  }

  /**
   * Port transport: drop the oldest audio until `keep` frames are left. Whole
   * packets go first; the packet being played is cut short, so the queue lands
   * on `keep` and not below it.
   */
  #dropTo(keep: number): void {
    while (this.#queued > keep && this.#queue.length > 1) {
      const packet = this.#queue[0];
      const left = (packet?.length ?? 0) / 2 - this.#offset;
      if (this.#queued - left < keep) {
        this.#offset += this.#queued - keep;
        this.#queued = keep;
        return;
      }
      this.#queue.shift();
      this.#offset = 0;
      this.#queued -= left;
    }
  }

  #pullQueue(outL: Float32Array, outR: Float32Array): number {
    let got = 0;
    while (got < outL.length && this.#queue.length > 0) {
      const packet = this.#queue[0];
      if (!packet) {
        break;
      }
      const total = packet.length / 2;
      const take = Math.min(total - this.#offset, outL.length - got);
      for (let k = 0; k < take; k += 1) {
        const at = (this.#offset + k) * 2;
        outL[got + k] = packet[at] ?? 0;
        outR[got + k] = packet[at + 1] ?? 0;
      }
      got += take;
      this.#offset += take;
      this.#queued -= take;
      if (this.#offset >= total) {
        this.#queue.shift();
        this.#offset = 0;
      }
    }
    return got;
  }
}

registerProcessor("emulator-audio", EmulatorProcessor);
