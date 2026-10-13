/**
 * Sizing shared by the audio controller and its worklet.
 *
 * These live in their own module so both sides read the same numbers: the
 * controller sizes its scratch buffers from them, and the worklet sizes its
 * ring. Duplicating them in two files would let the two halves of the ring
 * disagree, and a buffer overflow in the worklet is an audible click rather
 * than a visible bug.
 */

/**
 * The core's output rate, and the rate the AudioContext is asked for. Nothing
 * resamples, so the context has to run at this rate.
 */
export const SAMPLE_RATE = 44_100;

/**
 * Ring buffer capacity in stereo frames: 8192 is about 186 ms at 44.1 kHz.
 * It is a ceiling, not a target. The producer and the speaker run at the same
 * rate, so the fill level normally swings within about one emulated tick's
 * worth of samples (~16 ms at 60 Hz). The capacity is headroom for a late tick
 * or a stalled callback, not added latency.
 */
export const RING_FRAMES = 8192;
