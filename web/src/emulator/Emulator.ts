/**
 * The page's side of the emulator.
 *
 * The core runs in a worker (see `emulator.worker.ts`): the frame clock, the
 * presentation and the audio production all happen there. This class starts
 * that worker, hands it the canvas and the audio endpoint, and relays
 * requests. It keeps the frame count current from the worker's state messages,
 * and passes the rumble motor on as it reports it.
 *
 * Nothing here draws or paces. A busy page delays a UI update, never a frame
 * or a sample.
 */
import type { ButtonMask } from "./buttons";
import type { AudioEndpoint, HostMessage, WorkerMessage } from "./protocol";

export type EmulatorStatus = "idle" | "running" | "paused" | "error";

/** The game as the worker holds it at one instant. */
export interface Snapshot {
  /** Cartridge RAM, for the battery file. */
  battery: Uint8Array;
  /** The whole machine, to resume from (see `restore`). */
  state: Uint8Array;
  /** The last completed picture, as BGR555 words. */
  frame: Uint16Array;
}

/** What the page does with messages from the worker. */
export interface EmulatorHandlers {
  /** The emulator failed while running. */
  onError(message: string): void;
  /** Samples for the `page` audio route. The other routes never call it. */
  onAudio(samples: Float32Array): void;
  /**
   * The cartridge's rumble motor, once per state message while the game runs.
   * Cartridges without a motor always report false.
   */
  onRumble(on: boolean): void;
}

interface Pending {
  resolve: (reply: WorkerMessage) => void;
  reject: (error: Error) => void;
}

export class Emulator {
  readonly #worker: Worker;
  readonly #handlers: EmulatorHandlers;
  /** False until the worker says it can receive messages. */
  #ready = false;
  /** Messages sent before the worker was ready, in order. */
  readonly #queued: {
    message: HostMessage;
    transfer: Transferable[];
  }[] = [];
  readonly #pending = new Map<number, Pending>();
  #nextId = 1;
  #framesValue = 0;
  #statusValue: EmulatorStatus = "idle";

  /** Use `connect`, which also transfers the canvas and the audio endpoint. */
  constructor(worker: Worker, handlers: EmulatorHandlers) {
    this.#worker = worker;
    this.#handlers = handlers;
    this.#worker.onmessage = (event: MessageEvent<WorkerMessage>) => {
      this.#receive(event.data);
    };
    this.#worker.onerror = (event: ErrorEvent) => {
      this.#fail(event.message || "the emulator worker stopped");
    };
  }

  /**
   * Start the worker, and give it the canvas and the audio endpoint. A canvas
   * can be transferred only once, so connect at most once per canvas element.
   * Throws if the canvas cannot be transferred.
   */
  static connect(
    canvas: HTMLCanvasElement,
    audio: AudioEndpoint,
    handlers: EmulatorHandlers,
  ): Emulator {
    const offscreen = canvas.transferControlToOffscreen();
    const worker = new Worker(
      new URL("./emulator.worker.ts", import.meta.url),
      {
        type: "module",
      },
    );
    const emulator = new Emulator(worker, handlers);
    const transfer: Transferable[] = [offscreen];
    if (audio.kind === "port") {
      transfer.push(audio.port);
    }
    emulator.#send({ type: "init", canvas: offscreen, audio }, transfer);
    return emulator;
  }

  /**
   * Load a ROM into the worker, replacing any game it is running. Resolves once
   * the core is ready. Rejects if the ROM is not bootable.
   */
  async load(rom: Uint8Array, battery: Uint8Array | null): Promise<void> {
    const romCopy = rom.slice();
    const batteryCopy = battery ? battery.slice() : null;
    const transfer: Transferable[] = [romCopy.buffer];
    if (batteryCopy) {
      transfer.push(batteryCopy.buffer);
    }
    await this.#request(
      (id) => ({ type: "load", id, rom: romCopy, battery: batteryCopy }),
      transfer,
    );
  }

  /** The game as the worker holds it now: battery, save state and picture. */
  async snapshot(): Promise<Snapshot> {
    const reply = await this.#request((id) => ({ type: "snapshot", id }), []);
    if (reply.type !== "snapshot") {
      throw new Error("the emulator sent an unexpected reply");
    }
    return { battery: reply.battery, state: reply.state, frame: reply.frame };
  }

  /** Resume the loaded game from a save state. It stays paused until `start`. */
  async restore(state: Uint8Array): Promise<void> {
    const copy = state.slice();
    await this.#request(
      (id) => ({ type: "restore", id, state: copy }),
      [copy.buffer],
    );
  }

  start(): void {
    this.#statusValue = "running";
    this.#send({ type: "start" });
  }

  pause(): void {
    if (this.#statusValue !== "error") {
      this.#statusValue = "paused";
    }
    this.#send({ type: "pause" });
  }

  /** Write the whole held-button mask to the core. */
  setMask(mask: ButtonMask): void {
    this.#send({ type: "mask", mask });
  }

  /** Mix each frame with the ones before it by these weights, newest first. */
  setBlend(weights: readonly number[]): void {
    this.#send({ type: "blend", weights: [...weights] });
  }

  /** Stop the worker's game and release it. */
  dispose(): void {
    this.#send({ type: "dispose" });
    this.#worker.terminate();
    for (const request of this.#pending.values()) {
      request.reject(new Error("the emulator was stopped"));
    }
    this.#pending.clear();
    this.#statusValue = "idle";
  }

  get status(): EmulatorStatus {
    return this.#statusValue;
  }

  /** Emulated frames completed, as of the last state message. */
  get frameCount(): number {
    return this.#framesValue;
  }

  #send(message: HostMessage, transfer: Transferable[] = []): void {
    if (!this.#ready) {
      this.#queued.push({ message, transfer });
      return;
    }
    this.#worker.postMessage(message, transfer);
  }

  #request(
    build: (id: number) => HostMessage,
    transfer: Transferable[],
  ): Promise<WorkerMessage> {
    const id = this.#nextId;
    this.#nextId += 1;
    return new Promise((resolve, reject) => {
      this.#pending.set(id, { resolve, reject });
      this.#send(build(id), transfer);
    });
  }

  #receive(message: WorkerMessage): void {
    switch (message.type) {
      case "ready":
        this.#ready = true;
        for (const { message: queued, transfer } of this.#queued) {
          this.#worker.postMessage(queued, transfer);
        }
        this.#queued.length = 0;
        return;
      case "state":
        this.#framesValue = message.frames;
        // A state message can still be in flight when the game pauses. It must
        // not start the motor again, since nothing would stop it.
        if (this.#statusValue === "running") {
          this.#handlers.onRumble(message.rumble);
        }
        return;
      case "audio":
        this.#handlers.onAudio(message.samples);
        return;
      case "loaded":
      case "restored":
      case "snapshot":
        this.#settle(message.id, message, null);
        return;
      case "error":
        if (message.id === null) {
          this.#fail(message.message);
        } else {
          this.#settle(message.id, null, new Error(message.message));
        }
        return;
    }
  }

  #settle(id: number, reply: WorkerMessage | null, error: Error | null): void {
    const request = this.#pending.get(id);
    if (!request) {
      return;
    }
    this.#pending.delete(id);
    if (error) {
      request.reject(error);
    } else if (reply) {
      request.resolve(reply);
    }
  }

  #fail(message: string): void {
    this.#statusValue = "error";
    for (const request of this.#pending.values()) {
      request.reject(new Error(message));
    }
    this.#pending.clear();
    this.#handlers.onError(message);
  }
}
