/**
 * How the picture is drawn, as the pause sheet sets it. Kept in localStorage, so
 * a choice lasts past a reload. Storage can be missing or refused (a private
 * window, say), and then the settings last as long as the page.
 */
import { BLEND_MODES } from "./emulator/blend";
import { GRID_OFF, GRID_ON } from "./emulator/grid";
import type { Emulator } from "./emulator/Emulator";

export interface PictureSettings {
  /** The frame blend, as an index in BLEND_MODES. */
  readonly blend: number;
  /** Whether the pixel grid is drawn. */
  readonly grid: boolean;
  /** Whether Game Boy Color games are shown in the console's colors. */
  readonly color: boolean;
}

/** The 50/50 blend, since it removes the flicker of sprites that blink every other frame. */
const DEFAULTS: PictureSettings = { blend: 1, grid: true, color: true };

const STORAGE_KEY = "spelpojk.picture";

/** The stored settings. A value that is missing or not usable takes its default. */
export function loadPictureSettings(): PictureSettings {
  let stored: Partial<Record<keyof PictureSettings, unknown>> | null = null;
  try {
    stored = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "null");
  } catch {
    // No storage, or not JSON.
  }
  const { blend, grid, color } = stored ?? {};
  return {
    blend:
      typeof blend === "number" && BLEND_MODES[blend] ? blend : DEFAULTS.blend,
    grid: typeof grid === "boolean" ? grid : DEFAULTS.grid,
    color: typeof color === "boolean" ? color : DEFAULTS.color,
  };
}

export function savePictureSettings(settings: PictureSettings): void {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(settings));
  } catch {
    // The settings still hold until the page closes.
  }
}

/** Draw the emulator's picture by these settings. */
export function applyPictureSettings(
  host: Emulator,
  settings: PictureSettings,
): void {
  host.setBlend(BLEND_MODES[settings.blend]?.weights ?? [1]);
  const grid = settings.grid ? GRID_ON : GRID_OFF;
  host.setGrid(grid.gap, grid.level);
  host.setColorCorrection(settings.color);
}
