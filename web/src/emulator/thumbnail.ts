/**
 * A small picture of a frame, for the save-state list.
 *
 * The frame is the core's BGR555 words, and each one takes the same colour the
 * WebGL shader gives it (see `colour.ts`), so the thumbnail matches the screen.
 */
import { SCREEN_HEIGHT, SCREEN_WIDTH } from "./geometry";
import { screenColour } from "./colour";

/** Encode a frame as a PNG. The picture is pixel art, so PNG loses nothing. */
export function frameThumbnail(
  frame: Uint16Array,
  accurate: boolean,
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
  for (let i = 0; i < frame.length; i += 1) {
    const [r, g, b] = screenColour(frame[i] ?? 0, accurate);
    const at = i * 4;
    data[at] = r;
    data[at + 1] = g;
    data[at + 2] = b;
    data[at + 3] = 255;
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
