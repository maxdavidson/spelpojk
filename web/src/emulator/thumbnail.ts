/**
 * A small picture of a frame, for the save-state list.
 *
 * The renderer's own picture is used when there is one, so the thumbnail has the
 * colors on screen. Otherwise each BGR555 channel is widened to 8 bits the plain
 * way, as the renderer does without color correction.
 */
import { SCREEN_HEIGHT, SCREEN_WIDTH } from "./geometry";

/** A 5-bit channel as 8 bits: 31 maps to 255. */
function widen(value: number): number {
  return (value << 3) | (value >> 2);
}

/**
 * Encode a frame as a PNG. The picture is pixel art, so PNG loses nothing.
 * `picture` is the renderer's RGBA picture, top row first, if it has one.
 */
export function frameThumbnail(
  frame: Uint16Array,
  picture: Uint8Array | null,
): Promise<Blob> {
  const canvas = document.createElement("canvas");
  canvas.width = SCREEN_WIDTH;
  canvas.height = SCREEN_HEIGHT;
  const context = canvas.getContext("2d");
  if (!context) {
    return Promise.reject(new Error("no 2D canvas for the picture"));
  }
  const image = context.createImageData(SCREEN_WIDTH, SCREEN_HEIGHT);
  const data = image.data;
  if (picture) {
    data.set(picture);
  } else {
    for (let i = 0; i < frame.length; i += 1) {
      const pixel = frame[i] ?? 0;
      const at = i * 4;
      data[at] = widen(pixel & 31);
      data[at + 1] = widen((pixel >> 5) & 31);
      data[at + 2] = widen((pixel >> 10) & 31);
      data[at + 3] = 255;
    }
  }
  context.putImageData(image, 0, 0);
  return new Promise((resolve, reject) => {
    canvas.toBlob((blob) => {
      if (blob) {
        resolve(blob);
      } else {
        reject(new Error("the picture could not be encoded"));
      }
    }, "image/png");
  });
}
