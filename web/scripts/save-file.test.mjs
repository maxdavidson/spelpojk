// Checks which files are taken as a battery save. Run with `npm test`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { isSaveLength } from "../src/emulator/saveFile.ts";

const RAM = 32 * 1024;

test("a save is the cartridge's RAM, with or without a clock footer", () => {
  assert.ok(isSaveLength(RAM, RAM));
  assert.ok(isSaveLength(RAM + 44, RAM));
  assert.ok(isSaveLength(RAM + 48, RAM));
});

test("a cartridge with a clock and no RAM saves the footer alone", () => {
  assert.ok(isSaveLength(48, 0));
});

test("any other length is refused", () => {
  assert.ok(!isSaveLength(0, 0));
  assert.ok(!isSaveLength(RAM / 4, RAM));
  assert.ok(!isSaveLength(RAM * 4, RAM));
  assert.ok(!isSaveLength(RAM + 1, RAM));
});
