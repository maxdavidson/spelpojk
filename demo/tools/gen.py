#!/usr/bin/env python3
"""Generate the demo's data: tiles, maps, colour tables, sine tables, texts
and the song. Writes data.inc (constants) and data.asm (sections) into the
directory given as the only argument."""

import math
import os
import sys

OUT = sys.argv[1]
asm = []
inc = []


def const(name, value):
    inc.append(f"DEF {name} EQU {value}")


def emit(name, data, align=True):
    data = [b & 0xFF for b in data]
    asm.append(f'SECTION "{name}", ROM0{", ALIGN[8]" if align else ""}')
    asm.append(f"{name}::")
    for i in range(0, len(data), 16):
        asm.append("  db " + ",".join(f"${b:02X}" for b in data[i:i + 16]))


def clamp(v, lo=0.0, hi=1.0):
    return max(lo, min(hi, v))


def bgr(c):
    r, g, b = (int(round(clamp(x) * 31)) for x in c)
    return r | (g << 5) | (b << 10)


def mix(a, b, t):
    return tuple(x + (y - x) * t for x, y in zip(a, b))


def scale(a, s):
    return tuple(x * s for x in a)


def add(a, b):
    return tuple(x + y for x, y in zip(a, b))


def hsv(h, s, v):
    h = (h % 1.0) * 6
    i = int(h)
    f = h - i
    p, q, t = v * (1 - s), v * (1 - s * f), v * (1 - s * (1 - f))
    return [(v, t, p), (q, v, p), (p, v, t), (p, q, v), (t, p, v), (v, p, q)][i % 6]


def pages(colours):
    """A list of colours as a low-byte page followed by a high-byte page."""
    lo = [bgr(c) & 0xFF for c in colours] + [0] * (256 - len(colours))
    hi = [bgr(c) >> 8 for c in colours] + [0] * (256 - len(colours))
    return lo + hi


WHITE = (1.0, 1.0, 1.0)
BLACK = (0.0, 0.0, 0.0)

# --- Tiles -------------------------------------------------------------------


def tile_bytes(px):
    """8x8 colour indices (rows of 8) to 16 bytes of 2bpp."""
    out = []
    for row in px:
        lo = hi = 0
        for x, c in enumerate(row):
            lo |= (c & 1) << (7 - x)
            hi |= ((c >> 1) & 1) << (7 - x)
        out += [lo, hi]
    return out


FONT = {
    " ": ["......"] * 7,
    "A": [".####.", "##..##", "##..##", "######", "##..##", "##..##", "##..##"],
    "B": ["#####.", "##..##", "##..##", "#####.", "##..##", "##..##", "#####."],
    "C": [".####.", "##..##", "##....", "##....", "##....", "##..##", ".####."],
    "D": ["####..", "##.##.", "##..##", "##..##", "##..##", "##.##.", "####.."],
    "E": ["######", "##....", "##....", "#####.", "##....", "##....", "######"],
    "F": ["######", "##....", "##....", "#####.", "##....", "##....", "##...."],
    "G": [".####.", "##..##", "##....", "##.###", "##..##", "##..##", ".#####"],
    "H": ["##..##", "##..##", "##..##", "######", "##..##", "##..##", "##..##"],
    "I": [".####.", "..##..", "..##..", "..##..", "..##..", "..##..", ".####."],
    "J": ["...###", "....##", "....##", "....##", "##..##", "##..##", ".####."],
    "K": ["##..##", "##.##.", "####..", "###...", "####..", "##.##.", "##..##"],
    "L": ["##....", "##....", "##....", "##....", "##....", "##....", "######"],
    "M": ["##..##", "######", "######", "##..##", "##..##", "##..##", "##..##"],
    "N": ["##..##", "###.##", "######", "##.###", "##..##", "##..##", "##..##"],
    "O": [".####.", "##..##", "##..##", "##..##", "##..##", "##..##", ".####."],
    "P": ["#####.", "##..##", "##..##", "#####.", "##....", "##....", "##...."],
    "Q": [".####.", "##..##", "##..##", "##..##", "##.###", ".####.", "....##"],
    "R": ["#####.", "##..##", "##..##", "#####.", "####..", "##.##.", "##..##"],
    "S": [".####.", "##..##", "##....", ".####.", "....##", "##..##", ".####."],
    "T": ["######", "..##..", "..##..", "..##..", "..##..", "..##..", "..##.."],
    "U": ["##..##", "##..##", "##..##", "##..##", "##..##", "##..##", ".####."],
    "V": ["##..##", "##..##", "##..##", "##..##", "##..##", ".####.", "..##.."],
    "W": ["##..##", "##..##", "##..##", "##..##", "######", "######", "##..##"],
    "X": ["##..##", "##..##", ".####.", "..##..", ".####.", "##..##", "##..##"],
    "Y": ["##..##", "##..##", "##..##", ".####.", "..##..", "..##..", "..##.."],
    "Z": ["######", "....##", "...##.", "..##..", ".##...", "##....", "######"],
    "0": [".####.", "##..##", "##.###", "######", "###.##", "##..##", ".####."],
    "1": ["..##..", ".###..", "..##..", "..##..", "..##..", "..##..", ".####."],
    "2": [".####.", "##..##", "....##", "..###.", ".##...", "##....", "######"],
    "3": [".####.", "##..##", "....##", "..###.", "....##", "##..##", ".####."],
    "4": ["...##.", "..###.", ".####.", "##.##.", "######", "...##.", "...##."],
    "5": ["######", "##....", "#####.", "....##", "....##", "##..##", ".####."],
    "6": [".####.", "##....", "##....", "#####.", "##..##", "##..##", ".####."],
    "7": ["######", "....##", "...##.", "..##..", "..##..", "..##..", "..##.."],
    "8": [".####.", "##..##", "##..##", ".####.", "##..##", "##..##", ".####."],
    "9": [".####.", "##..##", "##..##", ".#####", "....##", "....##", ".####."],
    ".": ["......", "......", "......", "......", "......", ".##...", ".##..."],
    ",": ["......", "......", "......", "......", ".##...", ".##...", "##...."],
    "!": ["..##..", "..##..", "..##..", "..##..", "..##..", "......", "..##.."],
    "?": [".####.", "##..##", "....##", "..###.", "..##..", "......", "..##.."],
    "'": ["..##..", "..##..", ".##...", "......", "......", "......", "......"],
    "-": ["......", "......", "......", ".####.", "......", "......", "......"],
    ":": ["......", ".##...", ".##...", "......", ".##...", ".##...", "......"],
    "(": ["...##.", "..##..", ".##...", ".##...", ".##...", "..##..", "...##."],
    ")": [".##...", "..##..", "...##.", "...##.", "...##.", "..##..", ".##..."],
    "/": [".....#", "....##", "...##.", "..##..", ".##...", "##....", "#....."],
    "+": ["......", "..##..", "..##..", "######", "..##..", "..##..", "......"],
    "*": ["......", "#.##.#", ".####.", "######", ".####.", "#.##.#", "......"],
}
CHARS = " ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789.,!?'-:()/+*"
for ch in CHARS:
    g = FONT[ch]
    assert len(g) == 7 and all(len(r) == 6 for r in g), ch

T_BOB = 4
T_STAR = 8
T_LOGO = 16
T_FONT = 96
tiles = {}

# Solid tiles 0-3 (tile 0 is also the blank tile).
for c in range(4):
    tiles[c] = tile_bytes([[c] * 8] * 8)


def ball(r):
    px = []
    for y in range(8):
        row = []
        for x in range(8):
            dx, dy = x + 0.5 - 4, y + 0.5 - 4
            d = math.hypot(dx, dy)
            if d > r:
                row.append(0)
                continue
            hl = math.hypot(dx + r * 0.35, dy + r * 0.35)
            row.append(3 if hl < r * 0.38 else 2 if d < r * 0.78 else 1)
        px.append(row)
    return px


for i, r in enumerate([3.9, 2.9, 1.9]):
    tiles[T_BOB + i] = tile_bytes(ball(r))

star_a = [[0] * 8 for _ in range(8)]
for (x, y, c) in [(3, 3, 3), (2, 3, 2), (4, 3, 2), (3, 2, 2), (3, 4, 2),
                  (1, 3, 1), (5, 3, 1), (3, 1, 1), (3, 5, 1)]:
    star_a[y][x] = c
star_b = [[0] * 8 for _ in range(8)]
star_b[3][3] = star_b[3][4] = 2
star_c = [[0] * 8 for _ in range(8)]
star_c[3][3] = 1
for i, s in enumerate([star_a, star_b, star_c]):
    tiles[T_STAR + i] = tile_bytes(s)


def glyph_set(ch):
    return {(x, y) for y, r in enumerate(FONT[ch]) for x, c in enumerate(r)
            if c == "#"}


# Logo: "SPELPOJK", each glyph scaled 3x into 18x21, on a 160x32 canvas.
W, H = 160, 32
body = set()
for i, ch in enumerate("SPELPOJK"):
    for (gx, gy) in glyph_set(ch):
        for sy in range(3):
            for sx in range(3):
                body.add((i * 20 + 1 + gx * 3 + sx, 4 + gy * 3 + sy))
logo = [[0] * W for _ in range(H)]
for y in range(H):
    for x in range(W):
        p = (x, y)
        if p in body:
            top = (x, y - 1) not in body or (x, y - 2) not in body
            left = (x - 1, y) not in body
            logo[y][x] = 3 if top or left else 2
        elif any((x + dx, y + dy) in body
                 for dx in (-1, 0, 1) for dy in (-1, 0, 1)):
            logo[y][x] = 1
        elif (x - 2, y - 2) in body or (x - 1, y - 2) in body:
            logo[y][x] = 1
for ty in range(4):
    for tx in range(20):
        tiles[T_LOGO + ty * 20 + tx] = tile_bytes(
            [logo[ty * 8 + y][tx * 8:tx * 8 + 8] for y in range(8)])

# Font: 6x7 glyphs doubled vertically to 8x16 (two tiles). Colour 1 is the
# glyph, 3 its top edge, 2 a drop shadow.
for k, ch in enumerate(CHARS):
    g = glyph_set(ch)
    cell = [[0] * 8 for _ in range(16)]
    for y in range(16):
        for x in range(8):
            gy = y // 2
            if (x, gy) in g:
                cell[y][x] = 3 if (x, gy - 1) not in g else 1
    for y in range(16):
        for x in range(8):
            if cell[y][x] == 0 and x >= 1 and y >= 1:
                gx, gy = x - 1, (y - 1) // 2
                if (gx, gy) in g:
                    cell[y][x] = 2
    tiles[T_FONT + 2 * k] = tile_bytes(cell[:8])
    tiles[T_FONT + 2 * k + 1] = tile_bytes(cell[8:])

ntiles = max(tiles) + 1
tile_data = []
for i in range(ntiles):
    tile_data += tiles.get(i, [0] * 16)
emit("TileData", tile_data, align=False)
const("TILE_BYTES", len(tile_data))
const("T_BOB", T_BOB)
const("T_STAR", T_STAR)
const("T_FONT", T_FONT)


def encode(text):
    return [CHARS.index(c) for c in text.upper()]


# --- Maps --------------------------------------------------------------------

# $9800: rows 0-17 are the curtain (solid colour 3, palette 7, above
# sprites), rows 18-21 the logo, rows 26-27 the scroller, rows 28-29 the
# subtitle. Everything else is blank, palette 0.
map0 = [0] * 1024
attr0 = [0] * 1024
for r in range(18):
    for c in range(32):
        map0[r * 32 + c] = 3
        attr0[r * 32 + c] = 0x87
for r in range(4):
    for c in range(20):
        map0[(18 + r) * 32 + c] = T_LOGO + r * 20 + c
for i, k in enumerate(encode("GAME BOY COLOR DEMO")):
    map0[28 * 32 + i] = T_FONT + 2 * k
    map0[29 * 32 + i] = T_FONT + 2 * k + 1
emit("Map9800", map0, align=False)
emit("Attr9800", attr0, align=False)

# $9C00: the plasma. Each cell has a phase 0-27: tile = colour (phase % 4),
# palette = phase // 4. Per-line SCX/SCY and palette cycling animate it.
PH = 28
map1 = []
attr1 = []
for r in range(32):
    for c in range(32):
        v = (math.sin(2 * math.pi * c / 32)
             + 0.8 * math.sin(2 * math.pi * (c + 2 * r) / 32)
             + 0.6 * math.sin(2 * math.pi * (2 * c - r) / 32)
             + 0.5 * math.sin(2 * math.pi * 2 * r / 32))
        p = int((v + 3) / 6 * PH * 2) % PH
        map1.append(p % 4)
        attr1.append(p // 4)
emit("Map9C00", map1, align=False)
emit("Attr9C00", attr1, align=False)

# --- Sine tables ---------------------------------------------------------------

for amp in [127, 56, 40, 32, 28, 24, 16, 10, 6, 3, 2]:
    emit(f"Sin{amp}", [round(amp * math.sin(2 * math.pi * i / 256))
                       for i in range(256)])
emit("SinBobX", [round(68 * math.sin(2 * math.pi * i / 256)) for i in range(256)])
emit("SinBobY", [round(42 * math.sin(2 * math.pi * i / 256)) for i in range(256)])

# --- Flip tables (part 1) ----------------------------------------------------
# Per angle: half height of the logo band, the 8.8 source-row step per line,
# and flags (bit 7: back side, so rows are mirrored; bits 0-2: light level).
half, slo, shi, flags = [], [], [], []
for a in range(256):
    c = math.cos(2 * math.pi * a / 256)
    h = round(16 * abs(c))
    half.append(h)
    step = 4096 // h if h else 0
    slo.append(step & 0xFF)
    shi.append(step >> 8)
    light = round(6 * (0.15 + 0.85 * abs(c) ** 0.7))
    flags.append((0x80 if c < 0 else 0) | light)
emit("FlipTables", half + slo + shi + flags)

# WX for a curtain edge value v (offset by 64): covered, open or the edge.
emit("CurtainWX", [7 if v < 64 else 167 if v >= 224 else v - 57 for v in range(256)])

# --- Colour tables -------------------------------------------------------------


def chrome(row):
    u = clamp((row - 4) / 21)
    if u < 0.5:
        return mix((0.08, 0.16, 0.5), (0.75, 0.92, 1.0), u / 0.5)
    return mix((0.32, 0.12, 0.02), (1.0, 0.86, 0.42), (u - 0.5) / 0.5)


OUTLINE = (0.06, 0.02, 0.14)
cols = {k: [] for k in range(3)}
for level in range(8):
    for row in range(32):
        c2 = chrome(row)
        c3 = mix(c2, WHITE, 0.6)
        c1 = add(OUTLINE, scale(c2, 0.12))
        if level == 7:
            trio = [mix(c, WHITE, 0.45) for c in (c1, c2, c3)]
        else:
            s = 0.2 + 0.8 * level / 6
            trio = [scale(c, s) for c in (c1, c2, c3)]
        for k in range(3):
            cols[k].append(trio[k])
emit("Chrome", pages(cols[0]) + pages(cols[1]) + pages(cols[2]))


def grad(stops, n=144):
    out = []
    for y in range(n):
        for (y0, c0), (y1, c1) in zip(stops, stops[1:]):
            if y0 <= y <= y1:
                out.append(mix(c0, c1, (y - y0) / max(1, y1 - y0)))
                break
    return out


def flashes(g, tint):
    data = []
    for f in range(4):
        data += pages([add(c, scale(tint, 0.06 * f)) for c in g])
    return data


g1 = grad([(0, (0.10, 0.0, 0.22)), (60, (0.02, 0.02, 0.12)),
           (143, (0.0, 0.07, 0.14))])
emit("Grad1", flashes(g1, (0.7, 0.4, 1.0)))
g3 = grad([(0, (0.0, 0.0, 0.06)), (100, (0.10, 0.02, 0.18)),
           (126, (0.22, 0.05, 0.25)), (127, (0.3, 0.1, 0.3)),
           (128, (0.55, 0.65, 0.95)), (129, (0.0, 0.12, 0.28)),
           (143, (0.0, 0.02, 0.08))])
emit("Grad3", flashes(g3, (0.5, 0.5, 1.0)))

bar_lo, bar_hi = [], []
for hue in [(1.0, 0.2, 0.35), (0.2, 1.0, 0.45), (0.25, 0.5, 1.0), (1.0, 0.8, 0.2)]:
    for k in range(16):
        b = math.sin(math.pi * (k + 0.5) / 16)
        c = add(scale(hue, b ** 1.3), scale(WHITE, max(0, b - 0.8) * 2.5))
        bar_lo.append(bgr(c) & 0xFF)
        bar_hi.append(bgr(c) >> 8)
emit("Bars", bar_lo + bar_hi)

rain1 = [hsv(i / 256, 0.75, 1.0) for i in range(256)]
rain3 = [mix(c, WHITE, 0.6) for c in rain1]
emit("Rainbow", pages(rain1) + pages(rain3))
refl1 = [add(scale(c, 0.3), (0.0, 0.05, 0.16)) for c in rain1]
refl3 = [add(scale(c, 0.4), (0.0, 0.08, 0.2)) for c in rain3]
emit("Refl", pages(refl1) + pages(refl3))
const("SHADOW", bgr((0.06, 0.0, 0.12)))
const("REFL_SHADOW", bgr((0.0, 0.03, 0.1)))

# Part 3 logo shine: a light level per (row*4 - t*3), pre-shifted by 5.
emit("ShineTab", [min(6, round(3.5 + 3 * max(0.0, math.cos(2 * math.pi * i / 256)) ** 6)) << 5
                  for i in range(256)])


def ramp(stops):
    out = []
    for i in range(256):
        for (p0, c0), (p1, c1) in zip(stops, stops[1:]):
            if p0 <= i <= p1:
                t = (i - p0) / (p1 - p0)
                t = t * t * (3 - 2 * t)
                out.append(mix(c0, c1, t))
                break
    return out


fire = ramp([(0, (0.0, 0.0, 0.05)), (50, (0.55, 0.0, 0.1)), (100, (1.0, 0.35, 0.0)),
             (140, (1.0, 0.85, 0.1)), (160, (1.0, 1.0, 0.85)), (185, (1.0, 0.6, 0.1)),
             (220, (0.5, 0.0, 0.35)), (256, (0.0, 0.0, 0.05))])
ocean = ramp([(0, (0.0, 0.02, 0.12)), (60, (0.0, 0.25, 0.55)), (110, (0.1, 0.8, 0.9)),
              (140, (0.9, 1.0, 1.0)), (170, (0.2, 0.9, 0.6)), (215, (0.05, 0.25, 0.4)),
              (256, (0.0, 0.02, 0.12))])
acid = ramp([(0, (0.1, 0.0, 0.2)), (50, (0.9, 0.0, 0.7)), (100, (1.0, 0.9, 0.2)),
             (140, (0.3, 1.0, 0.2)), (190, (0.0, 0.5, 0.9)), (256, (0.1, 0.0, 0.2))])
emit("Ramps", pages(fire) + pages(ocean) + pages(acid))

# Bob palettes: 16 hues x 3 depths x 4 colours.
bob = []
for h in range(16):
    base = hsv(h / 16, 0.7, 1.0)
    for f in [1.0, 0.62, 0.36]:
        for c in [BLACK, scale(base, 0.35 * f), scale(base, f),
                  scale(mix(base, WHITE, 0.7), f)]:
            bob += [bgr(c) & 0xFF, bgr(c) >> 8]
emit("BobPal", bob, align=False)

obj = bob[:24]
for f in [1.0, 0.6, 0.35]:
    for c in [BLACK, scale((0.6, 0.7, 1.0), f), scale((0.9, 0.95, 1.0), f), scale(WHITE, f)]:
        obj += [bgr(c) & 0xFF, bgr(c) >> 8]
for c in [BLACK, (1.0, 0.75, 0.15), (0.12, 0.0, 0.18), WHITE]:
    obj += [bgr(c) & 0xFF, bgr(c) >> 8]
obj += [0] * 8
emit("ObjPalInit", obj, align=False)

# Stars: speedLo, speedHi, y, xlo, xhi, tile, attr, pad.
import random
rng = random.Random(7)
stars = []
for i in range(40):
    layer = i % 3
    speed = [512, 256, 128][layer]
    y = int(i * 144 / 40 + rng.random() * 3)
    stars += [speed & 0xFF, speed >> 8, y, 0, rng.randrange(256),
              T_STAR + layer, 0x80 | (3 + layer), 0]
emit("StarInit", stars, align=False)

# --- Texts -------------------------------------------------------------------

TEXT2 = ("WELCOME TO THE PLASMA... IT IS ONE STATIC TILEMAP: EVERY SCANLINE GETS "
         "ITS OWN SCX AND SCY, AND 28 PALETTE COLOURS CYCLE THROUGH A 256 STEP "
         "RAMP EACH FRAME. THESE LETTERS ARE 8X16 SPRITES RIDING A SINE WAVE, "
         "NEVER MORE THAN TEN ON A LINE. THE CURTAIN YOU JUST SAW IS THE WINDOW "
         "LAYER, PUSHED ACROSS WITH A NEW WX ON EVERY LINE... KEEP WATCHING!")
TEXT3 = ("SPELPOJK PRESENTS A GAME BOY COLOR DEMO! EVERYTHING IS A RASTER TRICK: "
         "IN DOUBLE SPEED, A STAT INTERRUPT REWRITES SCX, SCY, WX AND FOUR COLOURS "
         "ON EVERY SCANLINE. THE WATER IS THIS TEXT READ BACK UPSIDE DOWN THROUGH "
         "SCY, AND THE CURTAIN IS THE WINDOW WITH A NEW WX PER LINE. "
         "GREETINGS TO EVERYONE WHO EVER WROTE AN EMULATOR!")
assert len(TEXT2) <= 380, len(TEXT2)
assert len(TEXT3) <= 350, len(TEXT3)
t2 = encode(" " * 21 + TEXT2)
t3 = encode(" " * 20 + TEXT3)
emit("Text2", t2 + [0] * (420 - len(t2)), align=False)
emit("Text3", t3 + [0] * (420 - len(t3)), align=False)

# --- Song --------------------------------------------------------------------

SPEED = 6
const("SPEED", SPEED)
SEMI = {"C": 0, "C#": 1, "D": 2, "D#": 3, "E": 4, "F": 5, "F#": 6, "G": 7,
        "G#": 8, "A": 9, "A#": 10, "B": 11}


def note(name):
    """'A4' -> table index (C2 = 0)."""
    return (int(name[-1]) - 2) * 12 + SEMI[name[:-1]]


freqs = []
for i in range(84):
    f = 440 * 2 ** ((i + 36 - 69) / 12)
    freqs.append(min(2047, round(2048 - 131072 / f)))
emit("NoteFreq", sum(([x & 0xFF, x >> 8] for x in freqs), []), align=False)

EMPTY = [0] * 32


def pattern(cells):
    p = [0] * 32
    for row, (n, i) in cells.items():
        p[row * 2] = n
        p[row * 2 + 1] = i
    return p


def on(idx):
    return idx + 2


OFF = 1

PROG_A = [("A", 0), ("F", 1), ("C", 1), ("G", 1), ("A", 0), ("F", 1), ("G", 1), ("E", 1)]
PROG_B = [("D", 0), ("A#", 1), ("F", 1), ("C", 1), ("D", 0), ("A#", 1), ("E", 1), ("E", 1)]


def bass(root, inst=1):
    r = SEMI[root]
    base = note(f"{root}2") if r >= 4 else note(f"{root}3")
    return pattern({row: (on(base + (12 if (row // 2) % 2 else 0)), inst)
                    for row in range(0, 16, 2)})


def arp(root, major):
    base = note(f"{root}4")
    return pattern({row: (on(base), 2 if major else 1) for row in range(0, 16, 2)})


KICK, SNARE, HAT, OPEN, SOFT = 1, 2, 3, 4, 5


def drums(style):
    if style == "four":
        hits = {0: KICK, 4: KICK, 8: KICK, 12: KICK}
    elif style == "full":
        hits = {r: SOFT for r in range(1, 16, 2)}
        hits.update({0: KICK, 2: HAT, 4: SNARE, 6: HAT, 8: KICK, 10: KICK,
                     12: SNARE, 14: OPEN})
    elif style == "half":
        hits = {0: KICK, 4: HAT, 8: SNARE, 12: HAT, 14: SOFT}
    elif style == "fill":
        hits = {0: KICK, 2: HAT, 4: SNARE, 6: HAT}
        hits.update({r: SNARE for r in range(8, 16)})
    return pattern({r: (1, i) for r, i in hits.items()})


MEL_A = [
    [(0, "A4"), (4, "C5"), (6, "E5"), (8, "A5"), (12, "G5"), (14, "E5")],
    [(0, "F5"), (6, "E5"), (8, "C5"), (12, "A4")],
    [(0, "G4"), (4, "C5"), (6, "E5"), (8, "G5"), (14, "A5")],
    [(0, "B5"), (4, "A5"), (6, "G5"), (8, "D5"), (14, None)],
    [(0, "E5"), (2, "A5"), (4, "C6"), (8, "B5"), (10, "A5"), (12, "E5")],
    [(0, "F5"), (4, "A5"), (8, "C6"), (12, "A5")],
    [(0, "G5"), (4, "B5"), (8, "D6"), (12, "B5"), (14, "G5")],
    [(0, "G#5"), (8, "E5"), (12, "B4"), (15, None)],
]
MEL_B = [
    [(0, "D5"), (2, "F5"), (4, "A5"), (8, "D6"), (12, "C6"), (14, "A5")],
    [(0, "A#5"), (6, "A5"), (8, "F5"), (12, "D5")],
    [(0, "C5"), (2, "F5"), (4, "A5"), (8, "C6"), (12, "A5")],
    [(0, "G5"), (4, "E5"), (8, "C5"), (12, "E5"), (14, "G5")],
    [(0, "A5"), (4, "F5"), (6, "A5"), (8, "D6"), (14, "E6")],
    [(0, "F6"), (4, "D6"), (8, "A#5"), (12, "F5")],
    [(0, "E5"), (2, "G#5"), (4, "B5"), (8, "E6"), (12, "D6")],
    [(0, "B5"), (4, "G#5"), (8, "E5"), (12, None)],
]


def lead(events, inst=1, shift=0):
    cells = {}
    for row, n in events:
        cells[row] = (OFF, 0) if n is None else (on(note(n) + shift), inst)
    return pattern(cells)


bars = []  # (lead, arp, bass, drums)
for b in range(48):
    i = b % 8
    prog = PROG_B if 16 <= b < 32 else PROG_A
    root, major = prog[i]
    bs = bass(root, 2 if 24 <= b < 32 else 1)
    ar = arp(root, major == 1) if b >= 4 else EMPTY
    if b < 2:
        dr = drums("four")
    elif b % 8 == 7:
        dr = drums("fill")
    elif 24 <= b < 32:
        dr = drums("half")
    else:
        dr = drums("full")
    if 8 <= b < 16 or 32 <= b < 40:
        ld = lead(MEL_A[i])
    elif 40 <= b < 48:
        ld = lead(MEL_A[i], shift=12 if b < 44 else 0)
    elif 16 <= b < 24:
        ld = lead(MEL_B[i])
    elif 24 <= b < 32:
        ld = lead(MEL_B[i], inst=2, shift=-12)
    else:
        ld = EMPTY
    bars.append((ld, ar, bs, dr))

pats = [EMPTY]
order = []
for bar in bars:
    for p in bar:
        if p not in pats:
            pats.append(p)
        order.append(pats.index(p))
order.append(0xFF)
emit("SongOrder", order, align=False)
asm.append('SECTION "PatternTable", ROM0')
asm.append("PatternTable::")
for k in range(len(pats)):
    asm.append(f"  dw Pattern{k}")
for k, p in enumerate(pats):
    emit(f"Pattern{k}", p, align=False)

# Instruments. Ch1: duty, envelope, vibrato depth.
emit("Ch1Inst", [0x80, 0xB0, 2, 0x40, 0x93, 1], align=False)
# Ch2: duty, envelope, arpeggio offsets (minor, major).
emit("Ch2Inst", [0x40, 0x93, 3, 7, 0x40, 0x93, 4, 7], align=False)
# Ch3: wave, volume. Waves are 16 bytes of 4-bit samples, high nibble first.


def wave(fn):
    s = [max(0, min(15, round(fn(i / 32)))) for i in range(32)]
    return [(s[i] << 4) | s[i + 1] for i in range(0, 32, 2)]


saw = wave(lambda u: 15 * (0.6 * (1 - u) + 0.4 * (u < 0.5)))
tri = wave(lambda u: 15 * (1 - abs(2 * u - 1)))
asm.append('SECTION "Waves", ROM0, ALIGN[4]')
asm.append("Waves::")
asm.append("  db " + ",".join(f"${b:02X}" for b in saw + tri))
asm.append('SECTION "Ch3Inst", ROM0')
asm.append("Ch3Inst::")
asm.append("  dw Waves")
asm.append("  db $20")
asm.append("  dw Waves + 16")
asm.append("  db $20")
# Ch4: envelope, sequence pointer (NR43 per frame, $FF ends), flags
# (bit 0 kick, bit 1 snare).
drum_defs = [
    (0xF1, [0x45, 0x56, 0x67, 0x77], 1),
    (0xD2, [0x51, 0x22, 0x22, 0x32], 2),
    (0x31, [0x01], 0),
    (0x54, [0x01], 0),
    (0x21, [0x00], 0),
]
asm.append('SECTION "Ch4Inst", ROM0')
asm.append("Ch4Inst::")
for k, (env, seq, fl) in enumerate(drum_defs):
    asm.append(f"  db ${env:02X}")
    asm.append(f"  dw DrumSeq{k}")
    asm.append(f"  db {fl}")
for k, (env, seq, fl) in enumerate(drum_defs):
    asm.append(f"DrumSeq{k}:")
    asm.append("  db " + ",".join(f"${b:02X}" for b in seq + [0xFF]))
emit("VibTab", [0, 1, 2, 1, 0, -1, -2, -1], align=False)

os.makedirs(OUT, exist_ok=True)
with open(os.path.join(OUT, "data.asm"), "w") as f:
    f.write("\n".join(asm) + "\n")
with open(os.path.join(OUT, "data.inc"), "w") as f:
    f.write("\n".join(inc) + "\n")
print(f"{ntiles} tiles, {len(pats)} patterns, text {len(TEXT2)}/{len(TEXT3)}")
