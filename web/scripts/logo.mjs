/**
 * Draws the logo and writes every file made from it: the tab icon, the home-screen
 * icons and the library's wordmark. Run `npm run logo` after changing it.
 *
 * "Spelpojk" is Swedish for "game boy", so the mark is a smiling face made of a
 * Game Boy Color's controls: the D-pad is one eye, the B and A buttons are the
 * other. The shell is Atomic Purple, the see-through one, so the circuit board
 * shows faintly behind the face.
 *
 * It is drawn on a 32 by 32 grid, so 512 and 192 pixels are whole multiples and
 * every pixel stays square.
 */
import { writeFileSync } from "node:fs";
import { deflateSync } from "node:zlib";

const SHELL = "#8f7fd0";
const TRACE = "#7c6bbd";
const SOLDER = "#a598dd";
const INK = "#17131f";
/** The same as `--accent` in src/styles/base.css. */
const ACCENT = "#b3a4f5";
const TEXT = "#e6e9ee";

const GRID = 32;
const out = (path) => new URL(`../public/${path}`, import.meta.url);

/** The mark, as [color, x, y, width, height], painted in order. */
const mark = [
  [SHELL, 0, 0, 32, 32],
  // The circuit board inside: its traces and a chip, then the solder points.
  [TRACE, 0, 3, 12, 1],
  [TRACE, 12, 3, 1, 3],
  [TRACE, 12, 5, 8, 1],
  [TRACE, 20, 2, 9, 1],
  [TRACE, 28, 2, 1, 4],
  [TRACE, 28, 5, 4, 1],
  [TRACE, 2, 18, 1, 11],
  [TRACE, 2, 28, 9, 1],
  [TRACE, 0, 22, 3, 1],
  [TRACE, 29, 17, 1, 8],
  [TRACE, 24, 27, 8, 1],
  [TRACE, 24, 27, 1, 5],
  [TRACE, 14, 29, 5, 3],
  [SOLDER, 1, 3, 1, 1],
  [SOLDER, 12, 5, 1, 1],
  [SOLDER, 28, 5, 1, 1],
  [SOLDER, 2, 22, 1, 1],
  [SOLDER, 10, 28, 1, 1],
  [SOLDER, 24, 27, 1, 1],
  [SOLDER, 29, 17, 1, 1],
  // The left eye: the D-pad.
  [INK, 7, 8, 3, 9],
  [INK, 4, 11, 9, 3],
  // The right eye: B, then A above it, on the console's slope. The point midway
  // between them is level with the D-pad's center. The buttons are wider and
  // heavier than the D-pad, so it's the eyes together that are centered: the
  // margins match, and so does the weight on each side.
  [INK, 16, 11, 4, 6],
  [INK, 15, 12, 6, 4],
  [INK, 23, 8, 4, 6],
  [INK, 22, 9, 6, 4],
  // The smile.
  [INK, 8, 20, 2, 2],
  [INK, 10, 22, 2, 2],
  [INK, 12, 24, 8, 2],
  [INK, 20, 22, 2, 2],
  [INK, 22, 20, 2, 2],
];

/** The letters of the wordmark. `o` is a pixel in the accent color. */
const letters = {
  s: ["", "", ".###", "#...", ".##.", "...#", "###."],
  p: ["", "", "###.", "#..#", "#..#", "#..#", "###.", "#...", "#..."],
  e: ["", "", ".##.", "#..#", "####", "#...", ".###"],
  l: ["#.", "#.", "#.", "#.", "#.", "#.", ".#"],
  o: ["", "", ".##.", "#..#", "#..#", "#..#", ".##."],
  // Two columns wide: the stem on the right, the hook kicking out left on
  // the last row, the dot above the stem.
  j: [".o", "..", ".#", ".#", ".#", ".#", ".#", ".#", "##"],
  k: ["#...", "#...", "#..#", "#.#.", "##..", "#.#.", "#..#"],
};
const WORD_HEIGHT = 9;

/**
 * Pairs that sit one column closer than the default gap. The j's hook
 * reaches left into the column the previous letter leaves empty on its
 * descender rows, so "oj" can close up without the ink colliding; without
 * this the j would float two columns right of the o.
 */
const KERN = { oj: -1 };

function rect([color, x, y, width, height]) {
  return `<rect x="${x}" y="${y}" width="${width}" height="${height}" fill="${color}"/>`;
}

function svg(width, height, body) {
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${width} ${height}" shape-rendering="crispEdges">\n${body.join("\n")}\n</svg>\n`;
}

/** One PNG chunk: its length, type, data and checksum. */
function chunk(type, data) {
  const body = Buffer.concat([Buffer.from(type, "latin1"), data]);
  let crc = ~0;
  for (const byte of body) {
    crc ^= byte;
    for (let bit = 0; bit < 8; bit += 1) {
      crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0);
    }
  }
  const length = Buffer.alloc(4);
  length.writeUInt32BE(data.length);
  const check = Buffer.alloc(4);
  check.writeUInt32BE(~crc >>> 0);
  return Buffer.concat([length, body, check]);
}

/** The mark's color at each cell of the grid, as RGB bytes. */
const cells = Array.from({ length: GRID }, () => Array(GRID));
for (const [color, x, y, width, height] of mark) {
  for (let row = y; row < y + height; row += 1) {
    cells[row].fill(Buffer.from(color.slice(1), "hex"), x, x + width);
  }
}

/**
 * The mark as an RGB PNG, `size` pixels square, with `scale` pixels to a cell. A
 * mark smaller than the image is centered, and its edge cells run on outward, so
 * the shell and its traces still reach the sides.
 */
function png(size, scale = size / GRID) {
  const margin = (size - GRID * scale) / 2;
  const cell = (pixel) =>
    Math.min(GRID - 1, Math.max(0, Math.floor((pixel - margin) / scale)));
  const stride = 1 + size * 3;
  const pixels = Buffer.alloc(stride * size);
  for (let y = 0; y < size; y += 1) {
    for (let x = 0; x < size; x += 1) {
      cells[cell(y)][cell(x)].copy(pixels, y * stride + 1 + x * 3);
    }
  }
  const header = Buffer.alloc(13);
  header.writeUInt32BE(size, 0);
  header.writeUInt32BE(size, 4);
  // 8 bits a channel, RGB.
  header.set([8, 2], 8);
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", header),
    chunk("IDAT", deflateSync(pixels, { level: 9 })),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

function wordmark(word) {
  const rects = [];
  let left = 0;
  for (const [i, letter] of [...word].entries()) {
    const rows = letters[letter];
    rows.forEach((row, y) => {
      for (const { 0: run, index } of row.matchAll(/#+|o/g)) {
        const color = run === "o" ? ACCENT : TEXT;
        rects.push(rect([color, left + index, y, run.length, 1]));
      }
    });
    left +=
      Math.max(...rows.map((row) => row.length)) +
      1 +
      (KERN[letter + word[i + 1]] ?? 0);
  }
  return svg(left - 1, WORD_HEIGHT, rects);
}

// The tab and the page show the mark as it is, so it has its own round corners.
// The home screens cut theirs.
writeFileSync(
  out("favicon.svg"),
  svg(GRID, GRID, [
    `<clipPath id="tile"><rect width="${GRID}" height="${GRID}" rx="7"/></clipPath>`,
    `<g clip-path="url(#tile)">`,
    ...mark.map(rect),
    "</g>",
  ]),
);
writeFileSync(out("wordmark.svg"), wordmark("spelpojk"));
writeFileSync(out("icons/icon-512.png"), png(512));
// Android may cut a maskable icon down to a circle four fifths as wide, so the
// face is drawn smaller to stay inside it.
writeFileSync(out("icons/icon-maskable-512.png"), png(512, 12));
writeFileSync(out("icons/icon-192.png"), png(192));
// iOS asks for 180 and scales what it gets: 192 keeps the pixels whole.
writeFileSync(out("icons/apple-touch-icon.png"), png(192));
