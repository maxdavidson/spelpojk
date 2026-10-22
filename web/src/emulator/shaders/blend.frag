#version 300 es
// Pass 1: mix the frames into the picture, in sRGB, at the screen's size.
precision highp float;
precision highp int;
precision highp usampler2DArray;
uniform usampler2DArray u_history;
layout(std140) uniform Blend {
  // The weight of each frame, index 0 the newest, four to a vec4. Normalised on the
  // CPU, and zero beyond the frames there are.
  vec4 u_weights[BLEND_VECS];
  // x: how many weights count, from the newest. y: the layer of the newest frame.
  // z: 1 for SameBoy's accurate colors, 0 for the plain widening.
  ivec4 u_params;
};
in vec2 v_uv;
out vec4 o_color;

// The sRGB transfer function, exact. The canvas is sRGB, so a widened level is
// an sRGB value, and light is only linear once it is decoded. Copied in
// present.frag too: keep the two the same.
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
  for (int k = 0; k < BLEND_HISTORY; k++) {
    if (k >= u_params.x) {
      break;
    }
    int layer = (u_params.y - k + BLEND_HISTORY) % BLEND_HISTORY;
    mixed += u_weights[k >> 2][k & 3] * toLinear(color(texel, layer));
  }
  o_color = vec4(toSRGB(mixed), 1.0);
}
