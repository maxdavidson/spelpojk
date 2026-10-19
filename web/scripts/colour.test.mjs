// Checks the colour correction against values worked out from SameBoy's
// Modern - Accurate mode, and the layout of the table the renderer uploads. Run
// with `npm test`.
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  accurateColour,
  colourTable,
  COLOUR_TABLE_HEIGHT,
  COLOUR_TABLE_WIDTH,
  plainColour,
} from "../src/emulator/colour.ts";

const WHITE = 0x7fff;
const BLUE = 31 << 10;
const GREEN = 31 << 5;

test("the ends of the scale stay at the ends", () => {
  assert.deepEqual(accurateColour(WHITE), [255, 255, 255]);
  assert.deepEqual(accurateColour(0), [0, 0, 0]);
  assert.deepEqual(plainColour(WHITE), [255, 255, 255]);
});

test("a pure red or pure blue channel takes the curve alone", () => {
  assert.deepEqual(accurateColour(31), [255, 0, 0]);
});

test("green is mixed with blue in gamma 2.2", () => {
  // Blue at full with no green: the mix lifts green from 0 to 136.
  assert.deepEqual(accurateColour(BLUE), [0, 136, 255]);
  // Green at full with no blue: the mix takes green down from 255 to 224.
  assert.deepEqual(accurateColour(GREEN), [0, 224, 0]);
});

test("the plain widening is unchanged", () => {
  assert.deepEqual(plainColour(16), [132, 0, 0]);
});

test("the table has one texel per BGR555 word, row-major", () => {
  const table = colourTable(true);
  assert.equal(table.length, COLOUR_TABLE_WIDTH * COLOUR_TABLE_HEIGHT * 4);
  // Word w is at byte w * 4; the last word is the white one.
  const last = (COLOUR_TABLE_WIDTH * COLOUR_TABLE_HEIGHT - 1) * 4;
  assert.deepEqual([...table.slice(last, last + 4)], [255, 255, 255, 255]);
  const blue = BLUE * 4;
  assert.deepEqual([...table.slice(blue, blue + 4)], [0, 136, 255, 255]);
});
