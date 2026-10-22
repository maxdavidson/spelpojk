/**
 * The renderer's GLSL, kept in `shaders/` as plain files. Vite's `?raw` import
 * gives each file its text at build time, so there is nothing to fetch.
 *
 * `build` puts the `#define`s under the `#version` line, which GLSL requires on
 * the first line.
 */
import blendFrag from "./shaders/blend.frag?raw";
import fullscreenVert from "./shaders/fullscreen.vert?raw";
import presentFrag from "./shaders/present.frag?raw";
import { BLEND_HISTORY } from "./blend";

/** The blend's uniform block holds the weights four to a vec4, so this many vec4s. */
export const BLEND_VECS = Math.ceil(BLEND_HISTORY / 4);

function build(source: string, defines: Record<string, number> = {}): string {
  const header = Object.entries(defines)
    .map(([name, value]) => `#define ${name} ${value}\n`)
    .join("");
  return source.replace(/^#version[^\n]*\n/, (version) => version + header);
}

export const VERTEX_SOURCE = build(fullscreenVert);
export const BLEND_SOURCE = build(blendFrag, { BLEND_HISTORY, BLEND_VECS });
export const PRESENT_SOURCE = build(presentFrag);
