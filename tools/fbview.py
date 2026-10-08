"""Dev-only frame inspection: decode our stored-block PNGs, print ASCII art."""
import struct
import sys
import zlib


def read_png(path):
  d = open(path, 'rb').read()
  assert d[:8] == b'\x89PNG\r\n\x1a\n', path
  pos = 8
  raw = b''
  w = h = 0
  ctype = 0
  palette = None
  while pos < len(d):
    ln = struct.unpack('>I', d[pos:pos + 4])[0]
    kind = d[pos + 4:pos + 8]
    data = d[pos + 8:pos + 8 + ln]
    if kind == b'IHDR':
      w, h, depth, ctype, _, _, _ = struct.unpack('>IIBBBBB', data)
    elif kind == b'PLTE':
      palette = [data[i:i + 3] for i in range(0, len(data), 3)]
    elif kind == b'IDAT':
      raw += data
    pos += 12 + ln
  z = zlib.decompress(raw)
  if ctype == 2:  # RGB
    stride = w * 3 + 1
    rows = []
    for y in range(h):
      rows.append(z[y * stride + 1:(y + 1) * stride])
    return w, h, rows
  if ctype == 3:  # colormap
    assert palette is not None
    # 4-bit depth, filter byte per row
    stride = (w // 2) + 1
    rows = []
    for y in range(h):
      row = z[y * stride + 1:(y + 1) * stride]
      px = bytearray()
      for byte in row:
        for nib in (byte >> 4, byte & 0xF):
          r, g, b = palette[nib]
          px += bytes((r, g, b))
      rows.append(bytes(px[:w * 3]))
    return w, h, rows
  raise ValueError(f'unsupported color type {ctype} in {path}')


def to_bgr555(rows):
  """RGB rows -> list of BGR555 words (>>3 quantize, exact for our output)."""
  out = []
  for row in rows:
    for i in range(0, len(row), 3):
      r, g, b = row[i] >> 3, row[i + 1] >> 3, row[i + 2] >> 3
      out.append(r | (g << 5) | (b << 10))
  return out


CHARS = ' .:-=+*#%@'


def ascii_art(path, step=4):
  w, h, rows = read_png(path)
  out = [f'== {path} ==']
  for y in range(0, h, step):
    line = []
    for x in range(0, w, step // 2):
      r, g, b = rows[y][x * 3:x * 3 + 3]
      lum = (r + g + b) // 3
      line.append(CHARS[lum * len(CHARS) // 256])
    out.append(''.join(line))
  return '\n'.join(out)


if __name__ == '__main__':
  for p in sys.argv[1:]:
    print(ascii_art(p))
    print()
