/**
 * Messages between the page and the emulator worker.
 *
 * The worker owns the core, the frame clock and the frame presentation (the
 * canvas is transferred to it). The page keeps the UI, the input, and the
 * AudioContext. Battery and state requests carry an `id` so their replies can
 * be matched; everything else is fire-and-forget.
 */
import type { ButtonMask } from "./buttons";
import type { DebugStats } from "./debugStats";

/**
 * How audio samples get from the worker to the speaker. Chosen by the page,
 * once per AudioContext.
 *
 * - `sab`: a SharedArrayBuffer ring. The worker writes, the worklet reads, and
 *   neither waits on the page. Needs a cross-origin isolated page.
 * - `port`: the worklet node's own MessagePort, transferred to the worker. The
 *   worker posts sample packets to it. Used when SharedArrayBuffer is not
 *   available.
 * - `page`: no worklet at all (an insecure origin, or a browser without
 *   AudioWorklet). The worker posts sample packets to the page, which plays
 *   them through a ScriptProcessorNode.
 */
export type AudioEndpoint =
  | { kind: "sab"; ring: SharedArrayBuffer }
  | { kind: "port"; port: MessagePort }
  | { kind: "page" };

/** Page to worker. */
export type HostMessage =
  | {
      type: "init";
      canvas: OffscreenCanvas;
      audio: AudioEndpoint;
      shown: SharedArrayBuffer | null;
    }
  | {
      type: "load";
      id: number;
      rom: Uint8Array;
      battery: Uint8Array | null;
    }
  | { type: "start" }
  /** One display tick, stamped by the page's animation frame. */
  | { type: "tick"; time: number; sent: number }
  | { type: "pause" }
  | { type: "mask"; mask: ButtonMask }
  | { type: "blend"; weights: number[] }
  | { type: "grid"; gap: number; level: number }
  /** Color correction on (for Game Boy Color games) or off. */
  | { type: "color"; accurate: boolean }
  | { type: "screen"; width: number; height: number }
  | { type: "clock"; sound: boolean; speed: number }
  | { type: "presenter"; fromWorker: boolean }
  | { type: "tuning"; audioTarget: number; timerMs: number }
  | { type: "outputRate"; hz: number }
  | { type: "snapshot"; id: number }
  | { type: "restore"; id: number; state: Uint8Array }
  | { type: "dispose" };

/** Worker to page. */
export type WorkerMessage =
  | { type: "loaded"; id: number }
  | { type: "stats"; stats: DebugStats }
  /**
   * The battery RAM, the save state and the picture at one instant, so the
   * three always belong together.
   */
  | {
      type: "snapshot";
      id: number;
      battery: Uint8Array;
      state: Uint8Array;
      frame: Uint16Array;
      /** The picture as drawn, RGBA top row first, or null with no renderer. */
      picture: Uint8Array | null;
    }
  | { type: "restored"; id: number }
  /** A reply to a request (`id` set), or a failure with no request behind it. */
  | { type: "error"; id: number | null; message: string }
  /** Interleaved stereo samples. Sent only on the `page` route. */
  | { type: "audio"; samples: Float32Array }
  /**
   * The worker's message handler is set. The core is instantiated before that
   * (the wasm loads at module evaluation), and messages sent before this point
   * are dropped, so the page holds its messages until it arrives.
   */
  | { type: "ready" }
  /** Sent after every presented frame and after state changes. */
  | {
      type: "state";
      frames: number;
      rumble: boolean;
    };
