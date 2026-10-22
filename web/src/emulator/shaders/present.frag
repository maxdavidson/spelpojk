#version 300 es
// Pass 2: show the picture at the canvas's size. Plain, each screen pixel takes one
// picture pixel. With the LCD look on, the picture is drawn after SameBoy's MonoLCD
// filter, which despite its name keeps the colors: each pixel's edges darken, the
// pixels bleed softly into one another, and each lit point casts a faint shadow.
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

// The sRGB transfer function, exact. The canvas is sRGB, so a widened level is
// an sRGB value, and light is only linear once it is decoded. Copied in
// blend.frag too: keep the two the same.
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
// fading to full light across a band of width `band` inside it.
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
}
