// Fails unless the installed wasm-bindgen tools are the versions Cargo.lock pins.
// The crate, the CLI and the test runner must match exactly. The tools are not
// part of the repo, so every build and test checks them first.
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";

const lock = readFileSync(new URL("../../Cargo.lock", import.meta.url), "utf8");
const pinned = lock.match(/name = "wasm-bindgen"\nversion = "([^"]+)"/)?.[1];
if (!pinned) {
  console.error("Cargo.lock does not pin wasm-bindgen");
  process.exit(1);
}

let failed = false;
for (const tool of ["wasm-bindgen", "wasm-bindgen-test-runner"]) {
  let installed = null;
  try {
    installed = execFileSync(tool, ["--version"], { encoding: "utf8" })
      .trim()
      .split(" ")
      .at(-1);
  } catch {
    // Not on PATH: reported below.
  }
  if (installed !== pinned) {
    failed = true;
    console.error(
      `${tool} is ${installed ?? "not installed"}, but Cargo.lock pins wasm-bindgen ${pinned}.`,
    );
  }
}
if (failed) {
  console.error(
    `Install both with: cargo install wasm-bindgen-cli --version ${pinned} --locked`,
  );
  process.exit(1);
}
