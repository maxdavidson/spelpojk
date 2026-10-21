//! Throughput benchmark: emulated frames per second on four ROMs, one per
//! hot subsystem. `harness = false`, std only. See docs/benchmarking.md.
//!
//! Usage: `cargo bench -p spelpojk-core --bench engine -- [--json] [filter]`
//! Env: `BENCH_FRAMES` (frames per run, default 3000), `BENCH_JSON=1`.
//!
//! The checksum is an FNV-1a hash over the last completed frame (each pixel as
//! two little-endian bytes) after warm-up plus every run. It must not change
//! across an optimisation; wasm/bench/bench.mjs computes the same value.

use std::hint::black_box;
use std::path::PathBuf;
use std::time::Instant;

use spelpojk_core::Engine;

const FRAME_CYCLES: u64 = 154 * 456;
const WARMUP_FRAMES: u32 = 60;
const RUNS: usize = 5;
const FPS: f64 = 59.7275;

const WORKLOADS: [(&str, &str); 4] = [
  ("dmg-acid2", "dmg-acid2.gb"),
  ("cgb-acid2", "cgb-acid2.gbc"),
  ("cpu_instrs", "blargg/cpu_instrs_individual/01-special.gb"),
  ("dmg_sound", "blargg/dmg_sound_singles/01-registers.gb"),
];

struct Result {
  name: &'static str,
  median_ms: f64,
  min_ms: f64,
  checksum: u32,
}

fn fnv1a(pixels: &[u16]) -> u32 {
  let mut hash: u32 = 0x811c_9dc5;
  for pixel in pixels {
    for byte in pixel.to_le_bytes() {
      hash ^= u32::from(byte);
      hash = hash.wrapping_mul(0x0100_0193);
    }
  }
  hash
}

fn run(name: &'static str, rom: &str, frames: u32) -> Result {
  let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
    .join("tests/roms")
    .join(rom);
  let bytes = std::fs::read(&path).expect("read rom");
  let mut engine = Engine::new(bytes).expect("boot rom");
  for _ in 0..WARMUP_FRAMES {
    black_box(engine.tick_cycles(FRAME_CYCLES));
  }
  let mut samples = Vec::with_capacity(RUNS);
  for _ in 0..RUNS {
    let start = Instant::now();
    let mut cycles = 0_u64;
    for _ in 0..frames {
      cycles += u64::from(engine.tick_cycles(black_box(FRAME_CYCLES)));
    }
    let secs = start.elapsed().as_secs_f64();
    black_box(cycles);
    samples.push(secs * 1000.0 / f64::from(frames));
  }
  samples.sort_by(f64::total_cmp);
  Result {
    name,
    median_ms: samples[RUNS / 2],
    min_ms: samples[0],
    checksum: fnv1a(black_box(engine.completed_frame())),
  }
}

fn main() {
  let mut json = std::env::var("BENCH_JSON").is_ok_and(|v| v == "1");
  let mut filter = String::new();
  for arg in std::env::args().skip(1) {
    if arg == "--json" {
      json = true;
    } else if !arg.starts_with('-') {
      filter = arg;
    }
  }
  let frames: u32 = std::env::var("BENCH_FRAMES")
    .ok()
    .and_then(|v| v.parse().ok())
    .unwrap_or(3000);

  let results: Vec<Result> = WORKLOADS
    .iter()
    .filter(|(name, _)| name.contains(&filter))
    .map(|(name, rom)| run(name, rom, frames))
    .collect();

  if json {
    let body: Vec<String> = results
      .iter()
      .map(|r| {
        format!(
          "\"{}\":{{\"median_ms\":{:.5},\"min_ms\":{:.5},\"checksum\":\"{:08x}\"}}",
          r.name, r.median_ms, r.min_ms, r.checksum
        )
      })
      .collect();
    println!("{{{}}}", body.join(","));
    return;
  }

  let profile = if cfg!(debug_assertions) {
    "UNOPTIMISED (debug assertions on)"
  } else {
    "optimised (bench inherits release: lto=fat, codegen-units=1, opt-level=3)"
  };
  println!(
    "native | {profile} | {frames} frames x {RUNS} runs, {WARMUP_FRAMES} warm-up"
  );
  println!(
    "{:<12} {:>10} {:>10} {:>11}  checksum",
    "workload", "median ms", "min ms", "x realtime"
  );
  for r in &results {
    println!(
      "{:<12} {:>10.4} {:>10.4} {:>10.0}x  {:08x}",
      r.name,
      r.median_ms,
      r.min_ms,
      1000.0 / FPS / r.median_ms,
      r.checksum
    );
  }
}
