/**
 * Presents the core's frames with WebGL2.
 *
 * A 2D canvas would need a per-pixel conversion on the CPU and a fresh
 * `ImageData` handed to `putImageData` every frame, which Safari copies on the
 * main thread. Instead, the raw 16-bit BGR555 frame is uploaded unchanged into
 * an integer texture, and a fragment shader does the colour widening and the
 * nearest-neighbour sampling. Each frame is one texture upload and one draw.
 *
 * The optional frame blend mixes the frames of the last few emulated frames,
 * weighted, in linear light, to imitate the slow response of the Game Boy's LCD.
 * The frames sit
 * in a texture array used as a ring: each new frame overwrites the oldest layer,
 * and the shader reads every layer with its weight. Nothing is copied, and a
 * new set of weights needs no re-upload.
 */
import { BLEND_HISTORY } from "./blend";
import { SCREEN_HEIGHT, SCREEN_WIDTH } from "./geometry";

const VERTEX_SOURCE = `#version 300 es
in vec2 a_position;
out vec2 v_uv;
void main() {
  // Clip space runs bottom-up, but the frame is stored top row first.
  v_uv = vec2(a_position.x * 0.5 + 0.5, 0.5 - a_position.y * 0.5);
  gl_Position = vec4(a_position, 0.0, 1.0);
}`;

const FRAGMENT_SOURCE = `#version 300 es
precision highp float;
precision highp int;
precision highp usampler2DArray;
uniform usampler2DArray u_history;
// Weight of each frame, index 0 the newest. Normalised on the CPU.
uniform float u_weights[${BLEND_HISTORY}];
// The layer the newest frame was written to.
uniform int u_newest;
in vec2 v_uv;
out vec4 o_color;

// The sRGB transfer function, exact. The canvas is sRGB, so a widened level is
// an sRGB value, and light is only linear once it is decoded.
vec3 toLinear(vec3 c) {
  return mix(c / 12.92, pow((c + 0.055) / 1.055, vec3(2.4)), step(0.04045, c));
}

vec3 toSRGB(vec3 l) {
  return mix(
    l * 12.92,
    1.055 * pow(l, vec3(1.0 / 2.4)) - 0.055,
    step(0.0031308, l)
  );
}

// One BGR555 pixel of one layer as an sRGB colour. Each 5-bit channel is widened
// to 8 bits: (v << 3) | (v >> 2), so 31 -> 255.
vec3 colour(ivec2 texel, int layer) {
  uint pixel = texelFetch(u_history, ivec3(texel, layer), 0).r;
  // BGR555: red in bits 0-4, green in 5-9, blue in 10-14.
  vec3 level = vec3(uvec3(pixel, pixel >> 5u, pixel >> 10u) & 31u);
  return (level * 8.0 + floor(level / 4.0)) / 255.0;
}

void main() {
  ivec2 size = textureSize(u_history, 0).xy;
  ivec2 texel = min(ivec2(v_uv * vec2(size)), size - ivec2(1));
  // The frames are mixed as light, which the eye integrates over time, and only
  // then encoded for the canvas. With weights [1] the round trip is the identity.
  vec3 mixed = vec3(0.0);
  for (int k = 0; k < ${BLEND_HISTORY}; k++) {
    int layer = (u_newest - k + ${BLEND_HISTORY}) % ${BLEND_HISTORY};
    mixed += u_weights[k] * toLinear(colour(texel, layer));
  }
  o_color = vec4(toSRGB(mixed), 1.0);
}`;

/** Two triangles' worth of corners, as a strip covering clip space. */
const QUAD = new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]);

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

function link(gl: WebGL2RenderingContext): WebGLProgram {
  const program = gl.createProgram();
  if (!program) {
    throw new Error("could not create a WebGL program");
  }
  const vertex = compile(gl, gl.VERTEX_SHADER, VERTEX_SOURCE);
  const fragment = compile(gl, gl.FRAGMENT_SHADER, FRAGMENT_SOURCE);
  gl.attachShader(program, vertex);
  gl.attachShader(program, fragment);
  gl.linkProgram(program);
  gl.deleteShader(vertex);
  gl.deleteShader(fragment);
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
  #program: WebGLProgram | null = null;
  #buffer: WebGLBuffer | null = null;
  /** One layer per recent frame; frame `n` lives in layer `n % BLEND_HISTORY`. */
  #texture: WebGLTexture | null = null;
  #weightsLocation: WebGLUniformLocation | null = null;
  #newestLocation: WebGLUniformLocation | null = null;
  /** Frames drawn since the last `reset`. */
  #frames = 0;
  /** The weights as set, newest first; blank entries count as zero. */
  #weights: number[] = [1];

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
    const newest = this.#frames % BLEND_HISTORY;
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D_ARRAY, texture);
    gl.texSubImage3D(
      gl.TEXTURE_2D_ARRAY,
      0,
      0,
      0,
      newest,
      SCREEN_WIDTH,
      SCREEN_HEIGHT,
      1,
      gl.RED_INTEGER,
      gl.UNSIGNED_SHORT,
      pixels,
    );
    gl.uniform1i(this.#newestLocation, newest);
    gl.uniform1fv(this.#weightsLocation, this.#effectiveWeights());
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    this.#frames += 1;
  }

  /**
   * The weights over the frames there are: the ones beyond them are zero, and
   * the rest are scaled to sum to one.
   */
  #effectiveWeights(): Float32Array {
    const available = Math.min(this.#frames + 1, BLEND_HISTORY);
    const weights = new Float32Array(BLEND_HISTORY);
    let total = 0;
    for (let k = 0; k < available; k += 1) {
      const weight = this.#weights[k] ?? 0;
      weights[k] = weight;
      total += weight;
    }
    if (total <= 0) {
      weights.fill(0);
      weights[0] = 1;
      return weights;
    }
    for (let k = 0; k < available; k += 1) {
      weights[k] = (weights[k] ?? 0) / total;
    }
    return weights;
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
      gl.deleteBuffer(this.#buffer);
      gl.deleteProgram(this.#program);
    }
    this.#gl = null;
    this.#program = null;
    this.#buffer = null;
    this.#texture = null;
    this.#weightsLocation = null;
    this.#newestLocation = null;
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

    const program = link(gl);
    gl.useProgram(program);
    gl.uniform1i(gl.getUniformLocation(program, "u_history"), 0);
    this.#weightsLocation = gl.getUniformLocation(program, "u_weights");
    this.#newestLocation = gl.getUniformLocation(program, "u_newest");
    this.#program = program;

    const buffer = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
    gl.bufferData(gl.ARRAY_BUFFER, QUAD, gl.STATIC_DRAW);
    this.#buffer = buffer;
    const position = gl.getAttribLocation(program, "a_position");
    gl.enableVertexAttribArray(position);
    gl.vertexAttribPointer(position, 2, gl.FLOAT, false, 0, 0);

    // One 16-bit integer per pixel per layer, read with texelFetch: integer
    // textures cannot be filtered, and nearest-neighbour is what a pixel grid
    // wants.
    const texture = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D_ARRAY, texture);
    gl.texParameteri(gl.TEXTURE_2D_ARRAY, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D_ARRAY, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D_ARRAY, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D_ARRAY, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.texStorage3D(
      gl.TEXTURE_2D_ARRAY,
      1,
      gl.R16UI,
      SCREEN_WIDTH,
      SCREEN_HEIGHT,
      BLEND_HISTORY,
    );
    this.#texture = texture;
    this.#frames = 0;

    gl.viewport(0, 0, this.#canvas.width, this.#canvas.height);
  }
}
