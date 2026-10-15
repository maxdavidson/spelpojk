/**
 * Presents the core's frames with WebGL2.
 *
 * A 2D canvas would need a per-pixel conversion on the CPU and a fresh
 * `ImageData` handed to `putImageData` every frame, which Safari copies on the
 * main thread. Instead, the raw 16-bit BGR555 frame is uploaded unchanged into
 * an integer texture, and a fragment shader does the colour widening and the
 * nearest-neighbour sampling. Each frame is one texture upload and one draw.
 */
import { SCREEN_HEIGHT, SCREEN_WIDTH } from "./Emulator";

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
precision highp usampler2D;
uniform usampler2D u_frame;
in vec2 v_uv;
out vec4 o_color;
void main() {
  ivec2 size = textureSize(u_frame, 0);
  ivec2 texel = min(ivec2(v_uv * vec2(size)), size - ivec2(1));
  uint pixel = texelFetch(u_frame, texel, 0).r;
  // BGR555: red in bits 0-4, green in 5-9, blue in 10-14.
  vec3 level = vec3(uvec3(pixel, pixel >> 5u, pixel >> 10u) & 31u);
  // Widen each 5-bit channel to 8 bits: (v << 3) | (v >> 2), so 31 -> 255.
  o_color = vec4((level * 8.0 + floor(level / 4.0)) / 255.0, 1.0);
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
  if (!shader) throw new Error("could not create a WebGL shader");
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
  if (!program) throw new Error("could not create a WebGL program");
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
  private readonly canvas: HTMLCanvasElement;
  private gl: WebGL2RenderingContext | null = null;
  private program: WebGLProgram | null = null;
  private buffer: WebGLBuffer | null = null;
  private texture: WebGLTexture | null = null;

  constructor(canvas: HTMLCanvasElement) {
    this.canvas = canvas;
    // Losing a context drops every GL object, so rebuild them on restore. The
    // loss must be cancelled, or the browser never sends the restore.
    canvas.addEventListener("webglcontextlost", this.onLost);
    canvas.addEventListener("webglcontextrestored", this.onRestored);
    this.build();
  }

  /** Upload one completed frame of BGR555 pixels and draw it. */
  draw(pixels: Uint16Array): void {
    const gl = this.gl;
    if (!gl || gl.isContextLost() || !this.texture) return;
    gl.bindTexture(gl.TEXTURE_2D, this.texture);
    gl.texSubImage2D(
      gl.TEXTURE_2D,
      0,
      0,
      0,
      SCREEN_WIDTH,
      SCREEN_HEIGHT,
      gl.RED_INTEGER,
      gl.UNSIGNED_SHORT,
      pixels,
    );
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
  }

  /**
   * Release this renderer's GL objects. The context itself stays alive: the
   * canvas hands the same context to the next renderer (React StrictMode
   * mounts twice), and losing it here would leave that one unusable.
   */
  dispose(): void {
    this.canvas.removeEventListener("webglcontextlost", this.onLost);
    this.canvas.removeEventListener("webglcontextrestored", this.onRestored);
    const gl = this.gl;
    if (gl) {
      gl.deleteTexture(this.texture);
      gl.deleteBuffer(this.buffer);
      gl.deleteProgram(this.program);
    }
    this.gl = null;
    this.program = null;
    this.buffer = null;
    this.texture = null;
  }

  private readonly onLost = (event: Event): void => {
    event.preventDefault();
  };

  private readonly onRestored = (): void => {
    this.build();
  };

  private build(): void {
    const gl = this.canvas.getContext("webgl2", CONTEXT_OPTIONS);
    if (!gl) throw new Error("WebGL2 is not available in this browser");
    this.gl = gl;

    const program = link(gl);
    gl.useProgram(program);
    gl.uniform1i(gl.getUniformLocation(program, "u_frame"), 0);
    this.program = program;

    const buffer = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
    gl.bufferData(gl.ARRAY_BUFFER, QUAD, gl.STATIC_DRAW);
    this.buffer = buffer;
    const position = gl.getAttribLocation(program, "a_position");
    gl.enableVertexAttribArray(position);
    gl.vertexAttribPointer(position, 2, gl.FLOAT, false, 0, 0);

    // One 16-bit integer per pixel, read with texelFetch: integer textures
    // cannot be filtered, and nearest-neighbour is what a pixel grid wants.
    const texture = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, texture);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.texStorage2D(gl.TEXTURE_2D, 1, gl.R16UI, SCREEN_WIDTH, SCREEN_HEIGHT);
    this.texture = texture;

    gl.viewport(0, 0, this.canvas.width, this.canvas.height);
  }
}
