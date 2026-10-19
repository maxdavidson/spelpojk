/**
 * Presents the core's frames with WebGL2, using only WebGL2 core features (no
 * extensions), so it runs wherever WebGL2 does.
 *
 * A 2D canvas would need a per-pixel conversion on the CPU and a fresh
 * `ImageData` handed to `putImageData` every frame, which Safari copies on the
 * main thread. Instead, the raw 16-bit BGR555 frame is uploaded unchanged into
 * an integer texture, and a fragment shader does the color conversion and the
 * nearest-neighbour sampling. Each frame is one texture upload and two draws.
 *
 * The color conversion either widens each 5-bit channel plainly, or, for Game Boy
 * Color games, follows SameBoy's Modern - Accurate mode (Core/display.c,
 * `GB_convert_rgb15`): each channel goes through SameBoy's CGB curve, then green is
 * mixed with blue in gamma 2.2. The LCD does not respond like sRGB, and this is
 * SameBoy's model of how it does.
 *
 * The optional frame blend mixes the frames of the last few emulated frames,
 * weighted, in linear light, to imitate the slow response of the Game Boy's LCD.
 * The frames sit in a texture array used as a ring: each new frame overwrites the
 * oldest layer, and the shader reads every layer with its weight. Nothing is
 * copied, and a new set of weights needs no re-upload.
 *
 * The blend is drawn first, into a framebuffer the size of the screen. The canvas
 * is then drawn from that, at its own size, and that pass adds the optional LCD
 * look (the pixel edges and shadow). Its pixel gaps need more pixels than the
 * screen has, so the canvas is resized to the display (see `grid.ts`), but the
 * blend stays at the screen's size, however large the canvas is.
 *
 * Both passes draw one triangle that covers the screen, generated from
 * `gl_VertexID`, so there is no vertex buffer. Their parameters are uniform
 * blocks, and the samplers are sampler objects.
 */
import { BLEND_HISTORY } from "./blend";
import { SCREEN_HEIGHT, SCREEN_WIDTH } from "./geometry";

/** The blend's uniform block holds the weights four to a vec4, so this many vec4s. */
const BLEND_VECS = Math.ceil(BLEND_HISTORY / 4);
/** The blend block: the weights, then the taps and the newest layer as ints. */
const BLEND_BYTES = BLEND_VECS * 16 + 16;
/** Where each program's uniform block is bound: the blend's and the grid's. */
const BLEND_POINT = 0;
const GRID_POINT = 1;

const VERTEX_SOURCE = `#version 300 es
out vec2 v_uv;
void main() {
  // One triangle covers the screen. Its corners are (0,0), (2,0) and (0,2) in
  // corner space, which clip space takes to (-1,-1), (3,-1) and (-1,3).
  vec2 corner = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
  // Clip space runs bottom-up, but the frame is stored top row first.
  v_uv = vec2(corner.x, 1.0 - corner.y);
  gl_Position = vec4(corner * 2.0 - 1.0, 0.0, 1.0);
}`;

// The sRGB transfer function, exact. The canvas is sRGB, so a widened level is
// an sRGB value, and light is only linear once it is decoded.
const SRGB_FUNCTIONS = `
vec3 toLinear(vec3 c) {
  return mix(c / 12.92, pow((c + 0.055) / 1.055, vec3(2.4)), step(0.04045, c));
}

vec3 toSRGB(vec3 l) {
  return mix(
    l * 12.92,
    1.055 * pow(l, vec3(1.0 / 2.4)) - 0.055,
    step(0.0031308, l)
  );
}`;

/** Pass 1: mix the frames into the picture, in sRGB, at the screen's size. */
const BLEND_SOURCE = `#version 300 es
precision highp float;
precision highp int;
precision highp usampler2DArray;
uniform usampler2DArray u_history;
layout(std140) uniform Blend {
  // The weight of each frame, index 0 the newest, four to a vec4. Normalised on the
  // CPU, and zero beyond the frames there are.
  vec4 u_weights[${BLEND_VECS}];
  // x: how many weights count, from the newest. y: the layer of the newest frame.
  // z: 1 for SameBoy's accurate colors, 0 for the plain widening.
  ivec4 u_params;
};
in vec2 v_uv;
out vec4 o_color;
${SRGB_FUNCTIONS}

// SameBoy's CGB curve: a 5-bit channel's 8-bit level.
const float CGB_CURVE[32] = float[32](
  0.0, 6.0, 12.0, 20.0, 28.0, 36.0, 45.0, 56.0, 66.0, 76.0, 88.0, 100.0, 113.0,
  125.0, 137.0, 149.0, 161.0, 172.0, 182.0, 192.0, 202.0, 210.0, 218.0, 225.0,
  232.0, 238.0, 243.0, 247.0, 250.0, 252.0, 254.0, 255.0
);

// One BGR555 pixel of one layer as an sRGB color.
vec3 color(ivec2 texel, int layer) {
  uint pixel = texelFetch(u_history, ivec3(texel, layer), 0).r;
  // BGR555: red in bits 0-4, green in 5-9, blue in 10-14.
  ivec3 level = ivec3(uvec3(pixel, pixel >> 5u, pixel >> 10u) & 31u);
  if (u_params.z == 0) {
    // Plain: each channel widened to 8 bits, (v << 3) | (v >> 2), so 31 -> 255.
    vec3 v = vec3(level);
    return (v * 8.0 + floor(v / 4.0)) / 255.0;
  }
  vec3 c = vec3(CGB_CURVE[level.r], CGB_CURVE[level.g], CGB_CURVE[level.b]) / 255.0;
  if (level.g != level.b) {
    // Green mixed with blue, three to one, in gamma 2.2, rounded to 8 bits as
    // SameBoy does.
    float g = pow((pow(c.g, 2.2) * 3.0 + pow(c.b, 2.2)) / 4.0, 1.0 / 2.2);
    c.g = floor(g * 255.0 + 0.5) / 255.0;
  }
  return c;
}

void main() {
  ivec2 size = textureSize(u_history, 0).xy;
  ivec2 texel = min(ivec2(v_uv * vec2(size)), size - ivec2(1));
  // The frames are mixed as light, which the eye integrates over time, and only
  // then encoded. With weights [1] the round trip is the identity.
  vec3 mixed = vec3(0.0);
  for (int k = 0; k < ${BLEND_HISTORY}; k++) {
    if (k >= u_params.x) {
      break;
    }
    int layer = (u_params.y - k + ${BLEND_HISTORY}) % ${BLEND_HISTORY};
    mixed += u_weights[k >> 2][k & 3] * toLinear(color(texel, layer));
  }
  o_color = vec4(toSRGB(mixed), 1.0);
}`;

/**
 * Pass 2: show the picture at the canvas's size. Plain, each screen pixel takes one
 * picture pixel. With the LCD look on, the picture is drawn after SameBoy's MonoLCD
 * filter, which despite its name keeps the colors: each pixel's edges darken, the
 * pixels bleed softly into one another, and each lit point casts a faint shadow.
 */
const PRESENT_SOURCE = `#version 300 es
precision highp float;
precision highp int;
uniform sampler2D u_picture;
layout(std140) uniform Grid {
  // x: the share of each pixel's width that its edges take, half on each side (0 for
  // the plain picture). y: the light at a pixel's very edge, as a share of its light.
  vec2 u_grid;
};
in vec2 v_uv;
out vec4 o_color;
${SRGB_FUNCTIONS}

// The soft share of the smooth interpolation in the picture: the rest is the nearest texel.
const float BLOOM = 0.4;
// The shadow is the picture this far up and to the left, so each lit point casts a
// shadow down and to the right, and a dark pixel makes its neighbour look raised.
const vec2 SHADOW_OFFSET = vec2(0.6, 0.8);
// The share of the lit picture that stays; the rest is the darker of it and its shadow.
const float SHADOW_KEEP = 0.75;

// One picture texel, top row first, in linear light. Texels past the edge take the
// nearest one on it.
vec3 texel(ivec2 t) {
  ivec2 size = textureSize(u_picture, 0);
  t = clamp(t, ivec2(0), size - ivec2(1));
  // The picture's framebuffer was drawn bottom row first, so its rows are flipped.
  return toLinear(texelFetch(u_picture, ivec2(t.x, size.y - 1 - t.y), 0).rgb);
}

// The picture interpolated smoothly at q, in picture pixels, from the four texels
// around it, which are centred on their own pixel centres.
vec3 smoothPicture(vec2 q) {
  vec2 c = q - 0.5;
  ivec2 base = ivec2(floor(c));
  vec2 s = smoothstep(0.0, 1.0, fract(c));
  vec3 top = mix(texel(base), texel(base + ivec2(1, 0)), s.x);
  vec3 bottom = mix(texel(base + ivec2(0, 1)), texel(base + ivec2(1, 1)), s.x);
  return mix(top, bottom, s.y);
}

// The light an edge keeps at position f across a pixel: edge at the pixel's border,
// fading to full light across a band of width \`band\` inside it.
float edgeLight(float f, float band, float edge) {
  float d = min(f, 1.0 - f);
  return mix(edge, 1.0, clamp(d / band, 0.0, 1.0));
}

// The picture at q as the LCD shows it, before its shadow: the nearest texel with its
// edges darkened, blended with the smooth picture so the gaps are soft.
vec3 lcdPicture(vec2 q, float band, float edge) {
  vec3 raw = texel(ivec2(floor(q))) *
    edgeLight(fract(q.x), band, edge) * edgeLight(fract(q.y), band, edge);
  return mix(raw, smoothPicture(q), BLOOM);
}

void main() {
  ivec2 size = textureSize(u_picture, 0);
  // This canvas pixel's position on the picture's own pixel grid, top row first.
  vec2 picture = v_uv * vec2(size);
  if (u_grid.x <= 0.0) {
    ivec2 nearest = min(ivec2(picture), size - ivec2(1));
    nearest.y = size.y - 1 - nearest.y;
    o_color = vec4(texelFetch(u_picture, nearest, 0).rgb, 1.0);
    return;
  }
  // Each edge takes half the gap. The LCD's light is mixed in linear light, as the
  // blend is, and encoded once at the end.
  float band = 0.5 * u_grid.x;
  vec3 lit = lcdPicture(picture, band, u_grid.y);
  vec3 shadow = lcdPicture(picture - SHADOW_OFFSET, band, u_grid.y);
  lit = mix(min(shadow, lit), lit, SHADOW_KEEP);
  o_color = vec4(toSRGB(lit), 1.0);
}`;

const CONTEXT_OPTIONS: WebGLContextAttributes = {
  alpha: false,
  antialias: false,
  depth: false,
  stencil: false,
};

function compile(
  gl: WebGL2RenderingContext,
  type: number,
  source: string,
): WebGLShader {
  const shader = gl.createShader(type);
  if (!shader) {
    throw new Error("could not create a WebGL shader");
  }
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
    const log = gl.getShaderInfoLog(shader) ?? "";
    gl.deleteShader(shader);
    throw new Error(`WebGL shader failed to compile: ${log}`);
  }
  return shader;
}

/** A program from the shared vertex shader and one fragment shader. */
function link(gl: WebGL2RenderingContext, fragment: string): WebGLProgram {
  const program = gl.createProgram();
  if (!program) {
    throw new Error("could not create a WebGL program");
  }
  const vertex = compile(gl, gl.VERTEX_SHADER, VERTEX_SOURCE);
  const fragmentShader = compile(gl, gl.FRAGMENT_SHADER, fragment);
  gl.attachShader(program, vertex);
  gl.attachShader(program, fragmentShader);
  gl.linkProgram(program);
  gl.deleteShader(vertex);
  gl.deleteShader(fragmentShader);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
    const log = gl.getProgramInfoLog(program) ?? "";
    gl.deleteProgram(program);
    throw new Error(`WebGL program failed to link: ${log}`);
  }
  return program;
}

/**
 * Draws completed frames onto a canvas. Throws if the browser has no WebGL2,
 * or the shaders do not compile; the caller reports that to the player.
 */
export class FrameRenderer {
  readonly #canvas: OffscreenCanvas;
  #gl: WebGL2RenderingContext | null = null;
  /** Pass 1, the blend, and pass 2, the canvas with the grid. */
  #program: WebGLProgram | null = null;
  #presentProgram: WebGLProgram | null = null;
  #vertexArray: WebGLVertexArrayObject | null = null;
  /** One sampler for every texture: integer textures can only be read nearest. */
  #sampler: WebGLSampler | null = null;
  /** One layer per recent frame; frame `n` lives in layer `n % BLEND_HISTORY`. */
  #texture: WebGLTexture | null = null;
  /** The blended picture at the screen's size, and the framebuffer that draws it. */
  #picture: WebGLTexture | null = null;
  #framebuffer: WebGLFramebuffer | null = null;
  /** Whether the colors are SameBoy's accurate ones, or plainly widened. */
  #accurate = false;
  #blendBlock: WebGLBuffer | null = null;
  #gridBlock: WebGLBuffer | null = null;
  /**
   * The blend block's values, as floats and, over the same bytes, as ints; and the
   * grid block's values. Passed to the GPU as typed-array views.
   */
  readonly #blendData = new Float32Array(BLEND_BYTES / 4);
  readonly #blendInts = new Int32Array(this.#blendData.buffer);
  readonly #gridData = new Float32Array(2);
  /** Frames drawn since the last `reset`. */
  #frames = 0;
  /** The weights as set, newest first; blank entries count as zero. */
  #weights: number[] = [1];
  /** The grid's gap and its light, as set; a gap of 0 is no grid. */
  #gap = 0;
  #level = 1;

  constructor(canvas: OffscreenCanvas) {
    this.#canvas = canvas;
    // Losing a context drops every GL object, so rebuild them on restore. The
    // loss must be cancelled, or the browser never sends the restore.
    canvas.addEventListener("webglcontextlost", this.#onLost);
    canvas.addEventListener("webglcontextrestored", this.#onRestored);
    this.#build();
  }

  /**
   * Mix each frame with the ones before it by these weights, newest first. They
   * are normalised over the frames there are, so they need not sum to one; `[1]`
   * is no blend at all.
   */
  setBlend(weights: readonly number[]): void {
    this.#weights = weights.slice(0, BLEND_HISTORY);
    // Repaint, so a paused picture takes the new blend too.
    this.#paint();
  }

  /**
   * Draw the LCD look: `gap` is the share of each pixel's width that its edges
   * darken, half on each side, and `level` is the light at a pixel's very edge, as a
   * share of its light. A gap of 0 is the plain picture.
   */
  setGrid(gap: number, level: number): void {
    this.#gap = gap;
    this.#level = level;
    this.#paint();
  }

  /**
   * Show the colors as SameBoy's Modern - Accurate mode does, for a Game Boy Color
   * game, or plainly widened, as the original Game Boy's greys are.
   */
  setColorCorrection(accurate: boolean): void {
    if (accurate === this.#accurate) {
      return;
    }
    this.#accurate = accurate;
    this.#paint();
  }

  /**
   * Give the canvas a new size in pixels, and draw the picture at it. Setting the
   * size clears the canvas, so the picture is drawn again from the frames kept.
   */
  resize(width: number, height: number): void {
    this.#canvas.width = width;
    this.#canvas.height = height;
    this.#paint();
  }

  /**
   * Forget the frames before, so the next frame is not mixed with ones from an
   * earlier game or state. Called after a load or a restore.
   */
  reset(): void {
    this.#frames = 0;
  }

  /** Upload one completed frame of BGR555 pixels and draw it. */
  draw(pixels: Uint16Array): void {
    const gl = this.#gl;
    const texture = this.#texture;
    if (!gl || gl.isContextLost() || !texture) {
      return;
    }
    const layer = this.#frames % BLEND_HISTORY;
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D_ARRAY, texture);
    gl.texSubImage3D(
      gl.TEXTURE_2D_ARRAY,
      0,
      0,
      0,
      layer,
      SCREEN_WIDTH,
      SCREEN_HEIGHT,
      1,
      gl.RED_INTEGER,
      gl.UNSIGNED_SHORT,
      pixels,
    );
    this.#frames += 1;
    this.#paint();
  }

  /**
   * Draw the newest frame in the ring, mixed by the blend and with the grid, as
   * they are set. Nothing is uploaded, so this can draw the picture again.
   */
  #paint(): void {
    const gl = this.#gl;
    const texture = this.#texture;
    const picture = this.#picture;
    const framebuffer = this.#framebuffer;
    const blendBlock = this.#blendBlock;
    const gridBlock = this.#gridBlock;
    if (
      !gl ||
      gl.isContextLost() ||
      this.#frames === 0 ||
      !texture ||
      !picture ||
      !framebuffer ||
      !blendBlock ||
      !gridBlock
    ) {
      return;
    }

    // The parameters of both passes, each into its own block.
    const newest = (this.#frames - 1) % BLEND_HISTORY;
    const { weights, taps } = this.#effectiveWeights(
      Math.min(this.#frames, BLEND_HISTORY),
    );
    this.#blendData.set(weights);
    this.#blendInts[BLEND_VECS * 4] = taps;
    this.#blendInts[BLEND_VECS * 4 + 1] = newest;
    this.#blendInts[BLEND_VECS * 4 + 2] = this.#accurate ? 1 : 0;
    gl.bindBuffer(gl.UNIFORM_BUFFER, blendBlock);
    gl.bufferSubData(gl.UNIFORM_BUFFER, 0, this.#blendData);
    this.#gridData[0] = this.#gap;
    this.#gridData[1] = this.#level;
    gl.bindBuffer(gl.UNIFORM_BUFFER, gridBlock);
    gl.bufferSubData(gl.UNIFORM_BUFFER, 0, this.#gridData);

    // Pass 1: mix the frames into the picture, at the screen's own size. Every
    // pixel is written, so the old picture is not loaded first.
    gl.bindFramebuffer(gl.FRAMEBUFFER, framebuffer);
    gl.invalidateFramebuffer(gl.FRAMEBUFFER, [gl.COLOR_ATTACHMENT0]);
    gl.viewport(0, 0, SCREEN_WIDTH, SCREEN_HEIGHT);
    gl.useProgram(this.#program);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D_ARRAY, texture);
    gl.drawArrays(gl.TRIANGLES, 0, 3);

    // Pass 2: show the picture on the canvas, at the canvas's size, with the grid.
    // The canvas is not invalidated: WebKit then leaves it blank.
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.viewport(0, 0, this.#canvas.width, this.#canvas.height);
    gl.useProgram(this.#presentProgram);
    gl.activeTexture(gl.TEXTURE1);
    gl.bindTexture(gl.TEXTURE_2D, picture);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  }

  /**
   * The weights over the frames there are: the ones beyond them are zero, and
   * the rest are scaled to sum to one. `taps` counts the weights up to the last
   * one that is not zero, so the shader need not read the rest.
   */
  #effectiveWeights(available: number): {
    weights: Float32Array;
    taps: number;
  } {
    const weights = new Float32Array(BLEND_HISTORY);
    let total = 0;
    let taps = 1;
    for (let k = 0; k < available; k += 1) {
      const weight = this.#weights[k] ?? 0;
      weights[k] = weight;
      total += weight;
      if (weight > 0) {
        taps = k + 1;
      }
    }
    if (total <= 0) {
      weights.fill(0);
      weights[0] = 1;
      return { weights, taps: 1 };
    }
    for (let k = 0; k < available; k += 1) {
      weights[k] = (weights[k] ?? 0) / total;
    }
    return { weights, taps };
  }

  /**
   * Release this renderer's GL objects. The context stays alive, so a later
   * renderer on the same canvas can use it.
   */
  dispose(): void {
    this.#canvas.removeEventListener("webglcontextlost", this.#onLost);
    this.#canvas.removeEventListener("webglcontextrestored", this.#onRestored);
    const gl = this.#gl;
    if (gl) {
      gl.deleteTexture(this.#texture);
      gl.deleteTexture(this.#picture);
      gl.deleteFramebuffer(this.#framebuffer);
      gl.deleteBuffer(this.#blendBlock);
      gl.deleteBuffer(this.#gridBlock);
      gl.deleteSampler(this.#sampler);
      gl.deleteVertexArray(this.#vertexArray);
      gl.deleteProgram(this.#program);
      gl.deleteProgram(this.#presentProgram);
    }
    this.#gl = null;
    this.#program = null;
    this.#presentProgram = null;
    this.#vertexArray = null;
    this.#sampler = null;
    this.#texture = null;
    this.#picture = null;
    this.#framebuffer = null;
    this.#blendBlock = null;
    this.#gridBlock = null;
  }

  readonly #onLost = (event: Event): void => {
    event.preventDefault();
  };

  readonly #onRestored = (): void => {
    this.#build();
  };

  #build(): void {
    const gl = this.#canvas.getContext("webgl2", CONTEXT_OPTIONS);
    if (!gl) {
      throw new Error("WebGL2 is not available in this browser");
    }
    this.#gl = gl;

    // Each program reads its parameters from a uniform block, bound to a point.
    const blend = link(gl, BLEND_SOURCE);
    gl.useProgram(blend);
    gl.uniform1i(gl.getUniformLocation(blend, "u_history"), 0);
    gl.uniformBlockBinding(
      blend,
      gl.getUniformBlockIndex(blend, "Blend"),
      BLEND_POINT,
    );
    this.#program = blend;

    const present = link(gl, PRESENT_SOURCE);
    gl.useProgram(present);
    gl.uniform1i(gl.getUniformLocation(present, "u_picture"), 1);
    gl.uniformBlockBinding(
      present,
      gl.getUniformBlockIndex(present, "Grid"),
      GRID_POINT,
    );
    this.#presentProgram = present;

    // There is no vertex data, so the vertex array holds no attributes. It is
    // bound once, and stays bound for both passes.
    this.#vertexArray = gl.createVertexArray();
    gl.bindVertexArray(this.#vertexArray);

    // Integer textures can only be read unfiltered, and the picture is sampled
    // nearest-neighbour, so one sampler serves both texture units.
    this.#sampler = gl.createSampler();
    gl.samplerParameteri(this.#sampler, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
    gl.samplerParameteri(this.#sampler, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
    gl.samplerParameteri(this.#sampler, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.samplerParameteri(this.#sampler, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.bindSampler(0, this.#sampler);
    gl.bindSampler(1, this.#sampler);

    this.#blendBlock = this.#block(gl, BLEND_POINT, BLEND_BYTES);
    this.#gridBlock = this.#block(gl, GRID_POINT, this.#gridData.byteLength);

    // One 16-bit integer per pixel per layer, read with texelFetch: integer
    // textures cannot be filtered, and nearest-neighbour is what a pixel grid
    // wants.
    const texture = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D_ARRAY, texture);
    gl.texStorage3D(
      gl.TEXTURE_2D_ARRAY,
      1,
      gl.R16UI,
      SCREEN_WIDTH,
      SCREEN_HEIGHT,
      BLEND_HISTORY,
    );
    this.#texture = texture;

    // The blended picture, in sRGB and eight bits a channel, as the canvas takes
    // it: the same bytes a direct draw would have given it.
    const picture = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, picture);
    gl.texStorage2D(gl.TEXTURE_2D, 1, gl.RGBA8, SCREEN_WIDTH, SCREEN_HEIGHT);
    this.#picture = picture;

    const framebuffer = gl.createFramebuffer();
    gl.bindFramebuffer(gl.FRAMEBUFFER, framebuffer);
    gl.framebufferTexture2D(
      gl.FRAMEBUFFER,
      gl.COLOR_ATTACHMENT0,
      gl.TEXTURE_2D,
      picture,
      0,
    );
    const status = gl.checkFramebufferStatus(gl.FRAMEBUFFER);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    if (status !== gl.FRAMEBUFFER_COMPLETE) {
      throw new Error("the picture framebuffer is incomplete");
    }
    this.#framebuffer = framebuffer;

    this.#frames = 0;
  }

  /**
   * The picture as last drawn, before the grid: the blended frames in the colors
   * the renderer is set to, as RGBA bytes, top row first. Null without a picture.
   */
  readPicture(): Uint8Array<ArrayBuffer> | null {
    const gl = this.#gl;
    const framebuffer = this.#framebuffer;
    if (!gl || gl.isContextLost() || !framebuffer || this.#frames === 0) {
      return null;
    }
    const row = SCREEN_WIDTH * 4;
    const bottomUp = new Uint8Array(row * SCREEN_HEIGHT);
    gl.bindFramebuffer(gl.FRAMEBUFFER, framebuffer);
    gl.readPixels(
      0,
      0,
      SCREEN_WIDTH,
      SCREEN_HEIGHT,
      gl.RGBA,
      gl.UNSIGNED_BYTE,
      bottomUp,
    );
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    // The framebuffer's row 0 is the picture's bottom row.
    const picture = new Uint8Array(bottomUp.length);
    for (let y = 0; y < SCREEN_HEIGHT; y++) {
      const from = (SCREEN_HEIGHT - 1 - y) * row;
      picture.set(bottomUp.subarray(from, from + row), y * row);
    }
    return picture;
  }

  /** A uniform block's buffer, sized for the block and bound to its point. */
  #block(
    gl: WebGL2RenderingContext,
    point: number,
    bytes: number,
  ): WebGLBuffer {
    const buffer = gl.createBuffer();
    gl.bindBuffer(gl.UNIFORM_BUFFER, buffer);
    gl.bufferData(gl.UNIFORM_BUFFER, bytes, gl.DYNAMIC_DRAW);
    gl.bindBufferBase(gl.UNIFORM_BUFFER, point, buffer);
    return buffer;
  }
}
