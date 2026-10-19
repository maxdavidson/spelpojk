/**
 * The pixel grid: the dark edges between a Game Boy's pixels, with a faint shadow,
 * as SameBoy's LCD filter draws them. The colours are kept. The renderer
 * draws it on a canvas with more pixels than the screen, so the edges keep their
 * width at any size. Off is the plain picture, at the screen's own size.
 */
import { SCREEN_HEIGHT, SCREEN_WIDTH } from "./geometry";

/** A grid: the gap across each pixel, and how bright the gap is. */
export interface GridMode {
  readonly label: string;
  /** The gap across a pixel, as a share of the pixel's width; 0 for none. */
  readonly gap: number;
  /** The gap's light, as a share of the pixel's light. */
  readonly level: number;
}

/** The modes, in the order the pause sheet cycles through them. */
export const GRID_MODES: readonly GridMode[] = [
  { label: "off", gap: 0, level: 1 },
  // SameBoy's LCD filter: the outer sixth of each edge darkens to three quarters.
  { label: "on", gap: 1 / 3, level: 0.75 },
];

/** The widest canvas the grid is drawn on, in device pixels. */
export const GRID_MAX_WIDTH = 2560;

/**
 * The canvas size for the picture, in device pixels. Without a grid, the screen's
 * own size, which the browser scales. With one, the display's width, so each gap
 * is drawn at the display's resolution. `displayWidth` is the screen's width on the
 * page, in device pixels.
 */
export function canvasSize(
  displayWidth: number,
  grid: boolean,
): { width: number; height: number } {
  if (!grid) {
    return { width: SCREEN_WIDTH, height: SCREEN_HEIGHT };
  }
  const width = Math.min(
    GRID_MAX_WIDTH,
    Math.max(SCREEN_WIDTH, Math.round(displayWidth)),
  );
  return { width, height: Math.round((width * SCREEN_HEIGHT) / SCREEN_WIDTH) };
}
