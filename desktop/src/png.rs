//! Minimal PNG writer: 8-bit RGB, uncompressed IDAT (stored deflate
//! blocks). Dev tooling only; not optimized.

/// Write `rgb` (row-major RGB triplets) as a PNG file.
pub fn write_png(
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
        crc = if crc & 1 != 0 {
          (crc >> 1) ^ 0xEDB8_8320
        } else {
          crc >> 1
        };
      }
    }
    !crc
  }

  fn chunk(out: &mut Vec<u8>, kind: [u8; 4], data: &[u8]) {
    out.extend_from_slice(
      &u32::try_from(data.len())
        .expect("chunk too big")
        .to_be_bytes(),
    );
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
  // Adler-32: s1 starts at 1, s2 at 0.
  let mut s1 = 1u32;
  let mut s2 = 0u32;
  for &byte in &raw {
    s1 = (s1 + u32::from(byte)) % 65521;
    s2 = (s2 + s1) % 65521;
  }
  zlib.extend_from_slice(&((s2 << 16) | s1).to_be_bytes());

  let mut png = Vec::new();
  png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);
  let mut ihdr = Vec::new();
  ihdr.extend_from_slice(
    &u32::try_from(width).expect("width too big").to_be_bytes(),
  );
  ihdr.extend_from_slice(
    &u32::try_from(height).expect("height too big").to_be_bytes(),
  );
  ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit, RGB, deflate, no filter/interlace
  chunk(&mut png, *b"IHDR", &ihdr);
  chunk(&mut png, *b"IDAT", &zlib);
  chunk(&mut png, *b"IEND", &[]);

  let file = std::fs::File::create(path)?;
  std::io::Write::write_all(&mut std::io::BufWriter::new(file), &png)?;
  Ok(())
}
