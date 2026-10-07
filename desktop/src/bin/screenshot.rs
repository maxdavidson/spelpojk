//! Visual debugging: run a ROM headless and dump framebuffer PNGs.
//!
//! Usage: screenshot <rom> <frames> <every> <out-prefix>
//! Runs <frames> frames (70224 T-cycles each) and writes
//! `<out-prefix>-<frame>.png` every <every> frames. ROMs and screenshots
//! live outside the repo (`roms-local/`, `screenshots/`).
//!
//! PNG encoding is hand-rolled (uncompressed IDAT) to avoid dependencies.
use std::env;
use std::fs::File;
use std::io::{BufWriter, Write};

/// Minimal PNG writer: 8-bit RGB, uncompressed IDAT (stored deflate
/// blocks). Dev tooling only; not optimized.
fn write_png(
  path: &str,
  width: usize,
  height: usize,
  rgb: &[u8],
) -> std::io::Result<()> {
  // CRC-32 (ISO 3309, bitwise; fine at this size).
  fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
      crc ^= u32::from(byte);
      for _ in 0..8 {
        crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
      }
    }
    !crc
  }

  fn chunk(out: &mut Vec<u8>, kind: [u8; 4], data: &[u8]) {
    out.extend_from_slice(&u32::try_from(data.len()).expect("chunk too big").to_be_bytes());
    out.extend_from_slice(&kind);
    out.extend_from_slice(data);
    let mut tagged = Vec::with_capacity(4 + data.len());
    tagged.extend_from_slice(&kind);
    tagged.extend_from_slice(data);
    out.extend_from_slice(&crc32(&tagged).to_be_bytes());
  }

  assert_eq!(rgb.len(), width * height * 3);

  // Raw scanlines: filter byte 0 + RGB triplets.
  let stride = width * 3;
  let mut raw = Vec::with_capacity((stride + 1) * height);
  for y in 0..height {
    raw.push(0);
    raw.extend_from_slice(&rgb[y * stride..(y + 1) * stride]);
  }

  // zlib stream (CMF 0x78, FLG 0x01) with stored blocks (max 65535 each).
  let mut zlib = vec![0x78, 0x01];
  let blocks: Vec<&[u8]> = raw.chunks(65535).collect();
  for (i, block) in blocks.iter().enumerate() {
    zlib.push(u8::from(i + 1 == blocks.len()));
    // Chunks are capped at 65535 above, so the length always fits.
    let len = u16::try_from(block.len()).expect("stored block too big");
    zlib.extend_from_slice(&len.to_le_bytes());
    zlib.extend_from_slice(&(!len).to_le_bytes());
    zlib.extend_from_slice(block);
  }
  let mut adler = (1u32, 0u32);
  for &byte in &raw {
    adler.1 = (adler.1 + u32::from(byte)) % 65521;
    adler.0 = (adler.0 + adler.1) % 65521;
  }
  zlib.extend_from_slice(&((adler.0 << 16) | adler.1).to_be_bytes());

  let mut png = Vec::new();
  png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);
  let mut ihdr = Vec::new();
  ihdr.extend_from_slice(&width.to_be_bytes());
  ihdr.extend_from_slice(&height.to_be_bytes());
  ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit, RGB, deflate, no filter/interlace
  chunk(&mut png, *b"IHDR", &ihdr);
  chunk(&mut png, *b"IDAT", &zlib);
  chunk(&mut png, *b"IEND", &[]);

  let file = File::create(path)?;
  BufWriter::new(file).write_all(&png)?;
  Ok(())
}

/// BGR555 pixel to 24-bit RGB.
fn to_rgb(pixel: u16) -> [u8; 3] {
  let r = (pixel & 0x1F) as u8;
  let g = ((pixel >> 5) & 0x1F) as u8;
  let b = ((pixel >> 10) & 0x1F) as u8;
  let expand = |c: u8| (c << 3) | (c >> 2);
  [expand(r), expand(g), expand(b)]
}

fn button(name: &str) -> spelpojk::Button {
  use spelpojk::Button::{A, B, Down, Left, Right, Select, Start, Up};
  match name {
    "Right" => Right,
    "Left" => Left,
    "Up" => Up,
    "Down" => Down,
    "A" => A,
    "B" => B,
    "Select" => Select,
    "Start" => Start,
    other => panic!("unknown button {other}"),
  }
}

fn main() {
  // One frame = 154 lines x 456 T-cycles.
  const FRAME_CYCLES: u64 = 154 * 456;
  let args: Vec<String> = env::args().collect();
  if args.len() < 5 {
    eprintln!(
      "Usage: screenshot <rom> <frames> <every> <out-prefix> [--press BTN@FROM-TO]..."
    );
    std::process::exit(1);
  }
  let frames: u32 = args[2].parse().expect("frames must be a number");
  let every: u32 = args[3].parse().expect("every must be a number");
  // Scripted input: BTN@FROM-TO holds the button from frame FROM
  // (inclusive) to frame TO (exclusive).
  let mut presses: Vec<(spelpojk::Button, u32, u32)> = Vec::new();
  for arg in args.iter().skip(5) {
    let spec = arg.strip_prefix("--press=").expect("want --press=BTN@FROM-TO");
    let (name, range) = spec.split_once('@').expect("want BTN@FROM-TO");
    let (from, to) = range.split_once('-').expect("want FROM-TO");
    presses.push((
      button(name),
      from.parse().expect("FROM must be a number"),
      to.parse().expect("TO must be a number"),
    ));
  }
  let rom = std::fs::read(&args[1]).expect("failed to read ROM");
  let mut emu = spelpojk::Emulator::new(rom);

  for frame in 0..frames {
    for (button, from, to) in &presses {
      emu.set_button_pressed(*button, *from <= frame && frame < *to);
    }
    emu.tick_cycles(FRAME_CYCLES);
    if frame % every == 0 {
      let fb = emu.framebuffer();
      let mut rgb = Vec::with_capacity(fb.pixels.len() * 3);
      for &pixel in &fb.pixels {
        rgb.extend_from_slice(&to_rgb(pixel));
      }
      let path = format!("{}-{:04}.png", args[4], frame);
      write_png(&path, 160, 144, &rgb).expect("failed to write PNG");
      eprintln!("wrote {path}");
    }
  }
}
