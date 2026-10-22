#version 300 es
out vec2 v_uv;
void main() {
  // One triangle covers the screen. Its corners are (0,0), (2,0) and (0,2) in
  // corner space, which clip space takes to (-1,-1), (3,-1) and (-1,3).
  vec2 corner = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
  // Clip space runs bottom-up, but the frame is stored top row first.
  v_uv = vec2(corner.x, 1.0 - corner.y);
  gl_Position = vec4(corner * 2.0 - 1.0, 0.0, 1.0);
}
