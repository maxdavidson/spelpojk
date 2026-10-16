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
 * Frames the worklet waits for before it starts, on the SharedArrayBuffer ring:
 * 1024 is about 23 ms. The worker hands over one display tick's samples at a
 * time, about 17 ms at 60 Hz, so the prebuffer must cover a whole tick plus the
 * timing slack around it. It is the audio latency's floor, and the margin
 * against underruns. The ring never waits on the page, so a stall elsewhere
 * does not reach this path.
 */
export const RING_PREBUFFER_FRAMES = 1024;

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
