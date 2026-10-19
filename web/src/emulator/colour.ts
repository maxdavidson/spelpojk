/**
 * How a frame's BGR555 colours become the sRGB the screen shows.
 *
 * The plain way widens each 5-bit channel to 8 bits and calls the result sRGB. A
 * Game Boy Color's LCD does not respond that way, so "accurate" follows SameBoy's
 * Modern - Accurate mode (Core/display.c, `GB_convert_rgb15`): each channel goes
 * through a curve, then green is mixed with blue in gamma 2.2. There is no contrast
 * change and no ambient light tint.
 *
 * The renderer reads the colours from a table with one entry per BGR555 word, so
 * the curve and the mix are worked out once, not per pixel.
 */

/** The CGB curve: a 5-bit channel's value to its 8-bit level. */
const CGB_CURVE = [
  0, 6, 12, 20, 28, 36, 45, 56, 66, 76, 88, 100, 113, 125, 137, 149, 161, 172,
  182, 192, 202, 210, 218, 225, 232, 238, 243, 247, 250, 252, 254, 255,
];

/** The table holds every BGR555 word, 0 to 32767: 256 columns of 128 rows. */
export const COLOUR_TABLE_WIDTH = 256;
export const COLOUR_TABLE_HEIGHT = 128;

/** A colour as 8-bit red, green and blue. */
export type Rgb = readonly [number, number, number];

/** The plain widening: 31 maps to 255. */
export function plainColour(pixel: number): Rgb {
  const widen = (value: number): number => (value << 3) | (value >> 2);
  return [
    widen(pixel & 31),
    widen((pixel >> 5) & 31),
    widen((pixel >> 10) & 31),
  ];
}

/** SameBoy's Modern - Accurate colour for a BGR555 word. */
export function accurateColour(pixel: number): Rgb {
  const r = CGB_CURVE[pixel & 31] ?? 0;
  const g = CGB_CURVE[(pixel >> 5) & 31] ?? 0;
  const b = CGB_CURVE[(pixel >> 10) & 31] ?? 0;
  if (g === b) {
    return [r, g, b];
  }
  // Green is mixed with blue in linear light, weighted three to one.
  const gamma = 2.2;
  const linear = ((g / 255) ** gamma * 3 + (b / 255) ** gamma) / 4;
  return [r, Math.round(linear ** (1 / gamma) * 255), b];
}

/** The colour a BGR555 word shows as, in the correction the caller asks for. */
export function screenColour(pixel: number, accurate: boolean): Rgb {
  return accurate ? accurateColour(pixel) : plainColour(pixel);
}

/**
 * The table the renderer uploads: RGBA8, one texel per BGR555 word, so word `w`
 * is at column `w & 255`, row `w >> 8`.
 */
export function colourTable(accurate: boolean): Uint8Array {
  const table = new Uint8Array(COLOUR_TABLE_WIDTH * COLOUR_TABLE_HEIGHT * 4);
  for (
    let pixel = 0;
    pixel < COLOUR_TABLE_WIDTH * COLOUR_TABLE_HEIGHT;
    pixel++
  ) {
    const [r, g, b] = screenColour(pixel, accurate);
    table.set([r, g, b, 255], pixel * 4);
  }
  return table;
}
