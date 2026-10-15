# Debugging the core in Chrome with DWARF

The web frontend runs the same Rust core as the desktop binaries. Because
wasm can carry DWARF, Chrome can show the original `.rs` sources, set
breakpoints in them, and step through them — no C++/JS guessing.

## Why it works here

`wasm-bindgen` **strips every debug section** unless told otherwise. Two
things are needed, and both are wired up:

1. Rust emits full DWARF for `wasm32-unknown-unknown` when built with
   `-C debuginfo=2`. Verified: `.debug_info`, `.debug_str`, `.debug_line`,
   `.debug_loc`, `.debug_abbrev` and `.debug_ranges`, DWARF32 version 4,
   ~101k DIEs.
2. `wasm-bindgen --keep-debug` passes those sections through to its output.

## The paths are already local

This is the part that makes DevTools' Filesystem feature the right tool.
`DW_AT_comp_dir` is absolute, and the directory/file names are relative to
it, so every source path in the DWARF resolves to a real on-disk file:

| What | Resolves to | Present? |
|-|-|-|
| spelpojk's own code | `/Users/max.davidson/Developer/spelpojk/core/src/**`, `wasm/src/**` | yes |
| crate dependencies | `/Users/max.davidson/.cargo/registry/src/index.crates.io-*/…` | yes |
| The Rust standard library | `/Users/max.davidson/.rustup/toolchains/*/lib/rustlib/src/rust/library/**` | yes, if the `rust-src` component is installed |

So Chrome only has to be *allowed* to read those folders.

## Setup

```sh
# in web/
npm run dev                  # predev builds both glue profiles, then serves
```

`npm run dev` serves the **debug** glue in `wasm/dist/debug/`, which is what you
want while debugging: the `development` export condition picks it under
Vite. `npm run build` ships the **release** glue in `wasm/dist/release/`, since
the production build takes the default export. The debug `.wasm` is about
4.7 MB against about 100 KB for release, so it must not end up in a release
bundle. Running `npx vite` directly skips the `predev` and `prebuild` hooks,
so it serves whatever was built last.

## In Chrome

1. Open the frontend (e.g. `http://127.0.0.1:5198/`) and load a ROM.
2. Install **C/C++ DevTools Support (DWARF)** from the Chrome Web Store.
3. DevTools → **Sources** → left sidebar → **Filesystem** → *Add folder to
   workspace*, and grant access to:
   - the repository root (for `core/src/**` and `wasm/src/**`), plus
   - `~/.cargo/registry/src` and
     `~/.rustup/toolchains/<toolchain>/lib/rustlib/src` if you want to step
     into dependency or `std` code.
4. Chrome will ask for confirmation per folder; the wasm's sources should
   then appear with their real contents, and breakpoints set in them will
   bind to wasm code addresses.

## Caveats

- **Localhost only.** Adding a folder to a workspace lets any page you visit
  read and edit it. Do not enable it on the open internet.
- Paths are machine-specific (they contain the home directory and the
  cargo registry hash), so a debug `.wasm` is not portable and is never
  committed. `wasm/dist/` is gitignored.
- Optimised code is still optimised. Line stepping can jump around or appear
  to run backwards because of inlining and scheduling. Use `--profile
  dev`-style builds if you need faithful stepping, at some speed cost.
- Chrome's DWARF support covers what the extension implements; it is aimed
  at C/C++ and while the DWARF here parses as standard and names spelpojk's
  own symbols, treating it as Rust-native is not guaranteed.
