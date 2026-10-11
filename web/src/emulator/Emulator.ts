/**
 * Owns the emulated machine: the wasm `Engine`, the frame clock, and the
 * audio pump. The React layer drives it and reads its framebuffer; nothing
 * in here imports React or touches the DOM, so it can be tested and reused
 * (a future worker port would only replace the `requestAnimationFrame` hook).
 *
 * ## Pacing: the emulator runs on wall-clock time, not on display refreshes
 *
 * The temptation is one emulated frame per `requestAnimationFrame`, which is
 * wrong in both directions: a 120 Hz panel would run the game twice as fast as
 * hardware, and a throttled or busy one (a backgrounded tab, a slow phone, a
 * display at 30 Hz) would run it slow. Game speed is a property of the
 * machine, not of the screen.
 *
 * So the loop is clock-driven. A Game Boy frame is a fixed number of master
 * clocks — 154 lines x 456 dots = 70 224 T-cycles — and the master clock is
 * 4 194 304 T-cycles per second. Every animation frame we measure the
 * elapsed wall-clock time, convert it into that many T-cycles, and run
 * exactly that much emulation. What is left over carries to the next tick, so
 * a frame budget that falls mid-frame is not thrown away.
 *
 * Presentation is then exactly what `requestAnimationFrame` is for: we draw
 * the current framebuffer when the browser is about to composite, which may
 * be more or less often than 59.7 fps and does not matter. Nothing about the
 * pacing depends on the draw.
 *
 * The audio makes this consistent rather than merely independent: the APU
 * produces 44 100 samples per second of emulated time, so pacing emulation by
 * wall-clock time also paces the audio. Let the two drift apart and the
 * worklet either starves or backs up, because the audio hardware is the one
 * clock here that nobody gets to negotiate with.
 */
import { BUTTONS, type Button, type ButtonMask } from "./buttons";
import { loadWasm, type WasmModule } from "./wasm";

/** Screen geometry, fixed by hardware. */
export const SCREEN_WIDTH = 160;
export const SCREEN_HEIGHT = 144;

/**
 * The Game Boy's master clock: 1 T-cycle per dot at 4.194304 MHz.
 * (Pan Docs "Clock speeds".)
 */
export const MASTER_CLOCK = 4_194_304;

/** One emulated frame: 154 lines x 456 dots. */
export const CYCLES_PER_FRAME = 154 * 456;

/**
 * The hardware frame rate, in frames per second. Not 60: 59.7275 is the real
 * number, and the 0.45% is the difference between "roughly PAL speed" and
 * "right" — audible as a slight pitch error over a long session.
 */
export const FRAMES_PER_SECOND = MASTER_CLOCK / CYCLES_PER_FRAME;

/**
 * Longest catch-up allowed, in emulated milliseconds. After a stall — a GC
 * pause, a tab that was hidden, a phone that locked — the elapsed time since
 * the last tick can be seconds. Running all of it at once would freeze the
 * page for that long, so the debt is capped and the game resumes slightly
 * behind real time instead. This is the standard emulator trade: a brief,
 * never-recovered slowdown is far better than a visible freeze.
 */
const MAX_CATCHUP_MS = 100;

export type EmulatorStatus = "idle" | "running" | "paused" | "error";

export class Emulator {
  private engine: import("../wasm/spelpojk_wasm.js").Engine;
  private raf = 0;
  /**
   * Whole emulated frames the engine has completed, as of the last tick.
   *
   * The core's own counter — it advances at the VBlank where a finished frame
   * is swapped into the buffer a host reads. Driving the presentation from it
   * (rather than from this class's own cycle accounting) is what makes the
   * picture tear-free at any refresh rate.
   */
  private framesCompleted = 0;
  /** Frames the engine had completed as of the last `present`. */
  private framesPresented = 0;
  /** Held button bits, merged from every input source. */
  private mask: ButtonMask = 0;
  /** Reused conversion buffer: one u16 per pixel, no per-frame allocation. */
  private pixels = new Uint16Array(SCREEN_WIDTH * SCREEN_HEIGHT);
  private statusValue: EmulatorStatus = "idle";
  /** Called with the RGBA frame whenever a new one is presented. */
  private onFrame: ((frame: ImageData) => void) | null = null;
  private audio: AudioSink | null = null;

  /** Timestamp of the previous tick, or 0 before the first one. */
  private lastTick = 0;
  /** Emulated T-cycles owed but not yet run, carried between ticks. */
  private cycleDebt = 0;

  private constructor(engine: import("../wasm/spelpojk_wasm.js").Engine) {
    this.engine = engine;
  }

  /** Build an engine from ROM bytes. Rejects if the ROM is not bootable. */
  static async create(rom: Uint8Array): Promise<Emulator> {
    const wasm: WasmModule = await loadWasm();
    const engine = new wasm.Engine(rom);
    return new Emulator(engine);
  }

  get status(): EmulatorStatus {
    return this.statusValue;
  }

  /** Press or release one button, without disturbing the other sources. */
  setButton(button: Button, pressed: boolean): void {
    const index = BUTTONS.indexOf(button);
    if (index < 0) return;
    // Read-modify-write the live bit so keyboard, gamepad and touch can all
    // drive the same mask without one source clobbering another's held
    // buttons.
    const bit = 1 << index;
    if (pressed) {
      this.mask |= bit;
    } else {
      this.mask &= ~bit;
    }
    this.engine.set_button(index, pressed);
  }

  /** Write an entire mask at once (gamepad reads, save-state restores). */
  setMask(mask: ButtonMask): void {
    this.mask = mask;
    for (const [index] of BUTTONS.entries()) {
      this.engine.set_button(index, (mask & (1 << index)) !== 0);
    }
  }

  get currentMask(): ButtonMask {
    return this.mask;
  }

  /** Register the frame callback. Pass `null` to stop receiving frames. */
  setFrameCallback(cb: ((frame: ImageData) => void) | null): void {
    this.onFrame = cb;
  }

  /** Attach the audio sink. Must be called from a user gesture on iOS. */
  setAudioSink(sink: AudioSink | null): void {
    this.audio = sink;
  }

  /**
   * Run one emulated frame, exactly. Used by a paused single-step rather than
   * by the running loop, which paces by clock instead (see the file header).
   */
  stepFrame(): void {
    this.engine.tick_cycles(CYCLES_PER_FRAME);
    this.pumpAudio();
    this.present();
  }

  /**
   * Advance emulation by the wall-clock time that has elapsed since the last
   * tick, and present the result. This is the whole loop.
   *
   * @param now `requestAnimationFrame`'s timestamp: the time this frame is
   *   due to be presented, on the same origin as `performance.now`.
   */
  tick(now: number): void {
    // The first tick only establishes the origin: with no previous timestamp
    // there is no elapsed time, and inventing some would run the game
    // instantly on the first frame.
    if (this.lastTick === 0) {
      this.lastTick = now;
      return;
    }

    let elapsed = now - this.lastTick;
    this.lastTick = now;
    // A clock that jumps backwards (the OS correcting the wall clock, a
    // resumed device) would otherwise subtract cycles and stall the game.
    if (elapsed <= 0) return;
    if (elapsed > MAX_CATCHUP_MS) {
      elapsed = MAX_CATCHUP_MS;
    }

    // Elapsed wall-clock seconds -> master clocks owed. A 60 Hz tick owes
    // 70 224*0.9979 ~ 70 045; a 120 Hz tick owes about half that, and the
    // remainder carries to the next tick in `cycleDebt`.
    this.cycleDebt += (elapsed / 1000) * MASTER_CLOCK;
    const owed = Math.floor(this.cycleDebt);
    if (owed === 0) {
      // Nothing owed yet, so nothing to emulate — but the browser is about to
      // composite, so show the frame we already have.
      return;
    }
    this.cycleDebt -= owed;
    this.engine.tick_cycles(owed);
    this.pumpAudio();

    // Present when the core reports a newly completed frame.
    //
    // The core publishes a frame exactly at the VBlank where the 144th line
    // finishes drawing, and this counter advances at that same instant. So a
    // present driven by it reads a buffer that was just swapped in whole.
    //
    // This replaces the previous guard, which compared a fractional local
    // count against the cycles *owed*: at 120 Hz each tick owes half a frame,
    // so the counter crossed an integer at an arbitrary point in the frame
    // and the read buffer held half of the new frame over half of the old.
    this.framesCompleted = this.engine.frames_completed();
    if (this.framesCompleted !== this.framesPresented) {
      this.framesPresented = this.framesCompleted;
      this.present();
    }
  }

  private present(): void {
    if (!this.onFrame) return;
    // The *completed* frame, not the one being drawn. The core keeps two
    // buffers and swaps them at each VBlank, so this is always a whole frame
    // no matter when the browser asks for it.
    const written = this.engine.copy_completed_frame_bgr555(this.pixels);
    if (written === 0) return;
    const frame = new ImageData(
      new Uint8ClampedArray(written * 4),
      SCREEN_WIDTH,
      SCREEN_HEIGHT,
    );
    const rgba = frame.data;
    for (let i = 0; i < written; i += 1) {
      const pixel = this.pixels[i] ?? 0;
      // 5-bit channel widened to 8 bits by replicating the high bits,
      // which is what the desktop frontend and wasm bridge do.
      const r5 = pixel & 0x1f;
      const g5 = (pixel >> 5) & 0x1f;
      const b5 = (pixel >> 10) & 0x1f;
      const o = i * 4;
      rgba[o] = (r5 << 3) | (r5 >> 2);
      rgba[o + 1] = (g5 << 3) | (g5 >> 2);
      rgba[o + 2] = (b5 << 3) | (b5 >> 2);
      rgba[o + 3] = 255;
    }
    this.onFrame(frame);
  }

  /**
   * Move whatever the APU has mixed since the last tick into the sink.
   * Drained on the same cadence as emulation rather than per presented
   * frame, so the audio stays aligned with the emulated clock no matter how
   * often the browser draws.
   */
  private pumpAudio(): void {
    if (!this.audio) return;
    const available = this.engine.audio_frames_available();
    if (available === 0) return;
    const capacity = this.audio.buffer.length / 2;
    const wanted = Math.min(available, capacity);
    if (wanted === 0) return;
    const written = this.engine.copy_audio_stereo(this.audio.buffer);
    if (written === 0) return;
    this.audio.commit(written);
    this.engine.consume_audio(written);
  }

  /** Battery-backed cartridge RAM, for persistence. Empty without a battery. */
  saveBattery(): Uint8Array {
    return this.engine.save_battery();
  }

  loadBattery(data: Uint8Array): void {
    this.engine.load_battery(data);
  }

  /** MBC5 rumble, forwarded to the device on games that use it. */
  get rumble(): boolean {
    return this.engine.rumble();
  }

  /**
   * Emulated frames completed since `start`, for the FPS readout.
   *
   * This counts the *game's* frames, not the display's: on a 120 Hz panel a
   * 60 fps game completes one emulated frame every two animation frames, so
   * counting presentation callbacks would read double.
   */
  get frameCount(): number {
    return this.framesCompleted;
  }

  start(): void {
    if (this.raf !== 0) return;
    this.statusValue = "running";
    // Reset the pacing clock: the elapsed time spent paused must not be
    // paid back as a burst of catch-up emulation on resume.
    this.lastTick = 0;
    this.cycleDebt = 0;
    const loop = (now: number) => {
      this.tick(now);
      this.raf = requestAnimationFrame(loop);
    };
    this.raf = requestAnimationFrame(loop);
  }

  pause(): void {
    if (this.raf !== 0) {
      cancelAnimationFrame(this.raf);
      this.raf = 0;
    }
    this.statusValue = "paused";
  }

  /** Stop the loop and release every held button. */
  dispose(): void {
    this.pause();
    this.setMask(0);
    this.onFrame = null;
    this.audio = null;
  }
}

/**
 * The audio half of the engine: receives N stereo frames the core has mixed
 * and blocks them for the worklet.
 *
 * The buffer is owned by the sink rather than by the emulator, because the
 * sink is what has to be sized for the worklet's block size; the emulator
 * just copies into whatever it is handed and says how much it wrote.
 */
export interface AudioSink {
  /** Scratch `i16` planes (L,R interleaved) the core copies into. */
  readonly buffer: Int16Array;
  /** Called with the number of stereo frames now populated in `buffer`. */
  commit(frames: number): void;
}
