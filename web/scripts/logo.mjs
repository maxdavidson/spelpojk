/**
 * Draws the logo and writes every file made from it: the tab icon, the home-screen
 * icons and the library's wordmark. Run `npm run logo` after changing it.
 *
 * "Spelpojk" is Swedish for "game boy", so the mark is a smiling face with a
 * D-pad and an A button for eyes. It has no hair on purpose: a dark
 * fringe makes it look like a real person, and not a nice one. It is drawn on a 32 by 32 grid, so 512
 * and 192 pixels are whole multiples and every pixel stays square. The face is
 * inside the middle circle that Android keeps of a maskable icon.
 */
import { writeFileSync } from "node:fs";
import { deflateSync } from "node:zlib";

const SKIN = "#7cc4ff";
const INK = "#04121f";
const BUTTON = "#ffd23f";
const TEXT = "#e6e9ee";

const GRID = 32;
const out = (path) => new URL(`../public/${path}`, import.meta.url);

/** The mark, as [color, x, y, width, height], painted in order. */
const mark = [
  [SKIN, 0, 0, 32, 32],
  // The left eye: the D-pad.
  [INK, 8, 8, 3, 9],
  [INK, 5, 11, 9, 3],
  // The right eye: the A button, lit.
  [INK, 20, 8, 5, 9],
  [INK, 19, 9, 7, 7],
  [INK, 18, 10, 9, 5],
  [BUTTON, 21, 10, 3, 5],
  [BUTTON, 20, 11, 5, 3],
  // The smile.
  [INK, 8, 20, 2, 2],
  [INK, 10, 22, 2, 2],
  [INK, 12, 24, 8, 2],
  [INK, 20, 22, 2, 2],
  [INK, 22, 20, 2, 2],
];

/** The letters of the wordmark. `o` is a pixel in the button's color. */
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

/** The mark as an RGB PNG, `size` pixels square: a multiple of the grid. */
function png(size) {
  const scale = size / GRID;
  const stride = 1 + size * 3;
  const pixels = Buffer.alloc(stride * size);
  for (const [color, x, y, width, height] of mark) {
    const rgb = Buffer.from(color.slice(1), "hex");
    for (let row = y * scale; row < (y + height) * scale; row += 1) {
      for (let column = x * scale; column < (x + width) * scale; column += 1) {
        rgb.copy(pixels, row * stride + 1 + column * 3);
      }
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
        const color = run === "o" ? BUTTON : TEXT;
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
writeFileSync(out("icons/icon-maskable-512.png"), png(512));
writeFileSync(out("icons/icon-192.png"), png(192));
// iOS asks for 180 and scales what it gets: 192 keeps the pixels whole.
writeFileSync(out("icons/apple-touch-icon.png"), png(192));
