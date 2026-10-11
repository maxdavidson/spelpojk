/**
 * The AudioWorklet processor: the thread that actually feeds the speakers.
 *
 * This file is loaded by `AudioWorklet.addModule` from a real URL that Vite
 * emits, not from a `Blob` built out of a string. That matters for more than
 * tidiness — a Blob source cannot import anything, so the ring buffer would
 * have to be duplicated by hand, and no debugger will set a breakpoint in a
 * string. Vite bundles this file and its imports together like any other, so
 * the ring's size comes from the same module the controller reads.
 *
 * Runs in an `AudioWorkletGlobalScope`: there is no `window`, no DOM, and no
 * `AudioContext` of its own. iOS Safari only provides this global from 14.5,
 * which is why `audio.ts` keeps a path that does not need it.
 */

import { RingBuffer } from "./ring-buffer";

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
  ctor: new () => AudioWorkletProcessor,
): void;

/** The packet the controller posts to the worklet. */
interface AudioMessage {
  left: Float32Array;
  right: Float32Array;
}

class EmulatorProcessor extends AudioWorkletProcessor {
  private readonly ring = new RingBuffer();

  constructor() {
    super();
    this.port.onmessage = (event: MessageEvent<AudioMessage>) => {
      const { left, right } = event.data;
      if (left && right) {
        this.ring.push(left, right, left.length);
      }
    };
  }

  process(_inputs: Float32Array[][], outputs: Float32Array[][]): boolean {
    const outL = outputs[0]?.[0];
    const outR = outputs[0]?.[1];
    if (!outL || !outR) return true;
    this.ring.pull(outL, outR, outL.length);
    // Returning true keeps the node alive so the graph is not torn down.
    return true;
  }
}

registerProcessor("emulator-audio", EmulatorProcessor);
