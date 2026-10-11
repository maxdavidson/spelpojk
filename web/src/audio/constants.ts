/**
 * Sizing shared by the audio controller and its worklet.
 *
 * These live in their own module so both sides read the same numbers: the
 * controller sizes its scratch buffers from them, and the worklet sizes its
 * ring. Duplicating them in two files would let the two halves of the ring
 * disagree, and a buffer overflow in the worklet is an audible click rather
 * than a visible bug.
 */

/** The core's output rate. Anything else would need resampling. */
export const SAMPLE_RATE = 44_100;

/**
 * Ring buffer size in stereo frames. 8 frames of gameplay is ~0.13 s: long
 * enough to absorb a dropped RAF frame without underrunning, short enough
 * that a pause does not replay stale audio.
 */
export const RING_FRAMES = 8192;
