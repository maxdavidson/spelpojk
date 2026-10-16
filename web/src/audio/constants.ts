/**
 * Sizing and timing shared by the audio controller, the emulator worker that
 * produces samples, and the worklet that plays them. Keeping them in one module
 * stops the halves disagreeing, and a ring overflow or underrun is an audible
 * click rather than a visible bug.
 */

/**
 * The core's output rate, and the rate the AudioContext is asked for. Nothing
 * resamples, so the context has to run at this rate.
 */
export const SAMPLE_RATE = 44_100;

/**
 * Ring capacity in stereo frames: 8192 is about 186 ms at 44.1 kHz. It must be
 * a power of two. It is headroom for a late tick, not added latency.
 */
export const RING_FRAMES = 8192;

/**
 * How often the worker runs the core and hands its samples to the ring, in
 * milliseconds. The samples a press produces wait in the ring for the fill level
 * ahead of them, so this interval sets how much audio is queued: a 4 ms pump
 * queues about 4 ms more than the prebuffer, where a per-frame pump queued
 * about 17 ms more.
 */
export const AUDIO_PUMP_MS = 4;

/**
 * Frames the worklet waits for before it starts, on the SharedArrayBuffer ring:
 * 512 is about 12 ms. It has to cover the worst gap between two pumps, so it is
 * the audio latency's floor and the margin against underruns. The ring never
 * waits on the page, so a stall elsewhere does not reach this path.
 */
export const RING_PREBUFFER_FRAMES = 512;

/**
 * The same, on the MessagePort fallback. Port messages go through the browser's
 * audio stack, which a main-thread stall delays, so the queue must cover the
 * longest stall the page is likely to see: 4096 frames is about 93 ms.
 */
export const PORT_PREBUFFER_FRAMES = 4096;

/**
 * The ScriptProcessorNode buffer size, for the page route used when there is no
 * AudioWorklet (an insecure origin). 4096 frames is about 93 ms at 44.1 kHz,
 * and the node runs on the main thread, so this route has the most latency.
 */
export const PAGE_BUFFER_FRAMES = 4096;
