/**
 * ZIP reading: pull the ROM out of an archive, with no third-party library.
 *
 * ROMs circulate as `.zip` far more often than as bare files, and carrying an
 * inflate implementation for that would be hundreds of kilobytes for one job.
 * The browser already has one: `DecompressionStream("deflate-raw")`, which is
 * exactly the stream a ZIP entry's compressed data holds. What is left here is
 * the container format, which has to be parsed whatever the compression, and
 * the CRC-32, which the platform does not provide.
 *
 * The container is parsed against the spec, not by guessing at the first PK
 * header found:
 *
 *  - The **central directory** is parsed, not the local headers. Each central
 *    entry carries the compressed and uncompressed sizes plus the local
 *    header's offset, so a file written with a streaming writer — which sets
 *    flag bit 3 and leaves zeros in the local header, appending the sizes in a
 *    trailing data descriptor — still yields exact bounds. Walking local
 *    headers instead would have to scan for `PK\7\8`, which also occurs inside
 *    compressed data.
 *  - The end-of-central-directory record is found by scanning *backwards*,
 *    because a trailing comment may follow it.
 *  - The CRC-32 in the central directory is verified. A truncated or mangled
 *    archive then fails with "checksum mismatch" rather than handing the core a
 *    silently-corrupted ROM that it rejects with a mapper error.
 *
 * Bounds on what is supported, all deliberate:
 *  - Deflate (method 8) and stored (method 0). Those are the only two methods
 *    real archivers emit by default. Encrypted entries are refused.
 *  - ZIP64 is not expanded. It engages at 4 GiB, and no Game Boy cartridge
 *    exceeds 8 MiB, so a 32-bit field is always enough; if one is not, this
 *    says so instead of reading a wrong size.
 *  - An entry declaring more than 8 MiB is refused, and inflation stops at its
 *    declared size, so a crafted entry cannot exhaust memory.
 */

/** A ROM extracted from an archive, with the name it should be stored under. */
interface ZippedRom {
  /** The archive member's filename, e.g. `Tetris.gb`. */
  name: string;
  bytes: Uint8Array;
}

/** Local file header: `PK\x03\x04`. */
const SIG_LOCAL = 0x0403_4b50;
/** Central directory file header: `PK\x01\x02`. */
const SIG_CENTRAL = 0x0201_4b50;
/** End of central directory record: `PK\x05\x06`. */
const SIG_EOCD = 0x0605_4b50;

/** Fixed part of a central-directory file header, before its name. */
const CENTRAL_FIXED = 46;
/** Fixed part of a local file header, before its name. */
const LOCAL_FIXED = 30;
/** Fixed part of the end-of-central-directory record. */
const EOCD_FIXED = 22;
/** Largest archive this will search: EOCD (22) + maximum comment (65535). */
const MAX_EOCD_SPAN = EOCD_FIXED + 0xffff;

/** A 32-bit field holding this value means its real value is in a ZIP64 record. */
const ZIP64_MARK = 0xffff_ffff;
/** General purpose flag bit 0: the entry is encrypted. */
const FLAG_ENCRYPTED = 0x0001;
/** The largest Game Boy cartridge: 512 banks of 16 KiB. */
const MAX_ROM_BYTES = 8 * 1024 * 1024;

/** True when this browser can inflate the deflate method ZIP uses. */
export function canInflateZips(): boolean {
  return typeof DecompressionStream === "function";
}

/** CRC-32 (IEEE 802.3), the polynomial ZIP uses, computed once. */
const CRC_TABLE: Uint32Array = (() => {
  const table = new Uint32Array(256);
  for (let n = 0; n < 256; n += 1) {
    let c = n;
    for (let k = 0; k < 8; k += 1) {
      c = c & 1 ? 0xedb8_8320 ^ (c >>> 1) : c >>> 1;
    }
    table[n] = c >>> 0;
  }
  return table;
})();

function crc32(data: Uint8Array): number {
  let c = 0xffff_ffff;
  for (let i = 0; i < data.length; i += 1) {
    const byte = data[i] ?? 0;
    c = (CRC_TABLE[(c ^ byte) & 0xff] ?? 0) ^ (c >>> 8);
  }
  return (c ^ 0xffff_ffff) >>> 0;
}

/** One entry from the central directory. */
interface Entry {
  name: string;
  method: number;
  encrypted: boolean;
  /** Offset of the entry's local file header. */
  localOffset: number;
  compressedSize: number;
  uncompressedSize: number;
  crc: number;
}

class ZipError extends Error {}

/** True when `bytes` opens with a local file header: the ZIP sniff test. */
function looksLikeZip(bytes: Uint8Array): boolean {
  if (bytes.length < LOCAL_FIXED) {
    return false;
  }
  return (
    new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength).getUint32(
      0,
      true,
    ) === SIG_LOCAL
  );
}

/** One decoder for every name: constructing one per entry is needless. */
const NAME_DECODER = new TextDecoder();

function readName(view: DataView, at: number, length: number): string {
  return NAME_DECODER.decode(
    new Uint8Array(view.buffer, view.byteOffset + at, length),
  );
}

function zip64Error(): ZipError {
  return new ZipError(
    "This .zip uses ZIP64, which is not supported. A Game Boy ROM is far " +
      "too small to need it, so re-create the archive without it.",
  );
}

/** Locate the end-of-central-directory record by scanning backwards. */
function findEocd(view: DataView): number {
  // The record ends the file unless a comment follows, so start from the end
  // and walk back. The comment can be up to 65535 bytes, hence the span cap.
  const earliest = Math.max(0, view.byteLength - MAX_EOCD_SPAN);
  for (let at = view.byteLength - EOCD_FIXED; at >= earliest; at -= 1) {
    if (view.getUint32(at, true) === SIG_EOCD) {
      return at;
    }
  }
  throw new ZipError(
    "This .zip is truncated or damaged: no end-of-central-directory record.",
  );
}

/** Read every entry out of the central directory. */
function readCentralDirectory(view: DataView): Entry[] {
  const eocd = findEocd(view);
  const count = view.getUint16(eocd + 10, true);
  const directorySize = view.getUint32(eocd + 12, true);
  const directoryOffset = view.getUint32(eocd + 16, true);

  // A ZIP64 archive sets these to all-ones and keeps the real values elsewhere.
  if (
    count === 0xffff ||
    directorySize === ZIP64_MARK ||
    directoryOffset === ZIP64_MARK
  ) {
    throw zip64Error();
  }
  const end = directoryOffset + directorySize;
  if (end > view.byteLength) {
    throw new ZipError("This .zip is damaged: its directory is out of bounds.");
  }

  const entries: Entry[] = [];
  let at = directoryOffset;
  for (let i = 0; i < count; i += 1) {
    if (at + CENTRAL_FIXED > end) {
      throw new ZipError(
        "This .zip is damaged: a directory entry is truncated.",
      );
    }
    if (view.getUint32(at, true) !== SIG_CENTRAL) {
      throw new ZipError("This .zip is damaged: its directory is malformed.");
    }

    const flags = view.getUint16(at + 8, true);
    const method = view.getUint16(at + 10, true);
    const crc = view.getUint32(at + 16, true);
    const compressedSize = view.getUint32(at + 20, true);
    const uncompressedSize = view.getUint32(at + 24, true);
    const nameLength = view.getUint16(at + 28, true);
    const extraLength = view.getUint16(at + 30, true);
    const commentLength = view.getUint16(at + 32, true);
    const localOffset = view.getUint32(at + 42, true);

    const next = at + CENTRAL_FIXED + nameLength + extraLength + commentLength;
    if (next > end) {
      throw new ZipError(
        "This .zip is damaged: a directory entry is truncated.",
      );
    }
    if (
      compressedSize === ZIP64_MARK ||
      uncompressedSize === ZIP64_MARK ||
      localOffset === ZIP64_MARK
    ) {
      throw zip64Error();
    }

    entries.push({
      name: readName(view, at + CENTRAL_FIXED, nameLength),
      method,
      encrypted: (flags & FLAG_ENCRYPTED) !== 0,
      localOffset,
      compressedSize,
      uncompressedSize,
      crc,
    });
    at = next;
  }
  return entries;
}

/** Byte offset where an entry's data begins, past its local header. */
function dataOffset(view: DataView, entry: Entry): number {
  const at = entry.localOffset;
  if (at + LOCAL_FIXED > view.byteLength) {
    throw new ZipError(`${entry.name}: its header is out of bounds.`);
  }
  if (view.getUint32(at, true) !== SIG_LOCAL) {
    throw new ZipError(
      `${entry.name}: its local header does not match the directory.`,
    );
  }
  const nameLength = view.getUint16(at + 26, true);
  const extraLength = view.getUint16(at + 28, true);
  const data = at + LOCAL_FIXED + nameLength + extraLength;
  const end = data + entry.compressedSize;
  if (end > view.byteLength) {
    throw new ZipError(
      `${entry.name}: its data runs past the end of the archive.`,
    );
  }
  return data;
}

/**
 * Inflate a raw-deflate stream through the browser's own decompressor.
 *
 * Output is capped at `limit`, the size the entry declares. That size comes
 * from whoever wrote the archive, so a crafted entry can claim a small size and
 * inflate to far more. Stopping at the cap keeps that output out of memory.
 */
async function inflateRaw(
  data: Uint8Array,
  limit: number,
): Promise<Uint8Array> {
  if (typeof DecompressionStream !== "function") {
    throw new ZipError(
      "This browser cannot decompress zips: the Compression Streams API is " +
        "unavailable. Extract the ROM first, or use a browser that has it.",
    );
  }
  let produced = 0;
  const cap = new TransformStream<Uint8Array, Uint8Array>({
    transform(chunk, controller) {
      produced += chunk.byteLength;
      if (produced > limit) {
        controller.error(
          new ZipError(
            "This .zip is damaged: an entry inflates past its declared size.",
          ),
        );
      } else {
        controller.enqueue(chunk);
      }
    },
  });
  // A Blob's stream is the cheapest way to hand a `Uint8Array` to a pipe.
  const inflated = new Blob([data as BlobPart])
    .stream()
    .pipeThrough(new DecompressionStream("deflate-raw"))
    .pipeThrough(cap);
  return new Uint8Array(await new Response(inflated).arrayBuffer());
}

/**
 * Which archive member is the ROM.
 *
 * Archives often hold several files: an OS leaves `__MACOSX/` and `.DS_Store`,
 * some carry a readme, and a few hold more than one ROM. The rule is a
 * candidate must look like a cartridge, and the largest candidate wins — a
 * 32 KB readme is never larger than the multi-megabyte ROM it sits beside.
 */
function pickRomEntry(entries: Entry[]): Entry {
  const files = entries.filter((entry) => !entry.name.endsWith("/"));

  const isJunk = (name: string) =>
    name.startsWith("__MACOSX/") ||
    /(^|\/)(\.DS_Store|desktop\.ini|thumbs\.db)$/i.test(name);

  const cartridges = files.filter(
    (entry) => !isJunk(entry.name) && /\.(gb|gbc)$/i.test(entry.name),
  );

  const pool =
    cartridges.length > 0
      ? cartridges
      : files.filter((entry) => !isJunk(entry.name));
  if (pool.length === 0) {
    throw new ZipError("This .zip contains no files.");
  }
  // Largest by uncompressed size: the ROM, not a readme beside it.
  return pool.reduce((best, entry) =>
    entry.uncompressedSize > best.uncompressedSize ? entry : best,
  );
}

/**
 * Extract the ROM from a `.zip` archive.
 *
 * @throws if the bytes are not a readable archive, hold no usable file, use an
 *   unsupported compression method, fail their CRC-32, or need ZIP64.
 */
async function readRomFromZip(bytes: Uint8Array): Promise<ZippedRom> {
  if (!looksLikeZip(bytes)) {
    throw new ZipError("This file is not a .zip archive.");
  }
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const entry = pickRomEntry(readCentralDirectory(view));

  if (entry.encrypted) {
    throw new ZipError(
      `${entry.name} is password-protected, which is not supported. Extract it first.`,
    );
  }
  if (entry.method !== 0 && entry.method !== 8) {
    const what =
      entry.method === 12
        ? "bzip2"
        : entry.method === 14
          ? "LZMA"
          : `method ${entry.method}`;
    throw new ZipError(
      `${entry.name} uses ${what} compression, which is not supported. Extract it first.`,
    );
  }
  if (entry.uncompressedSize > MAX_ROM_BYTES) {
    throw new ZipError(
      `${entry.name} is larger than any Game Boy cartridge, so it is not a ROM.`,
    );
  }

  const data = new Uint8Array(
    bytes.buffer,
    bytes.byteOffset + dataOffset(view, entry),
    entry.compressedSize,
  );
  const raw =
    entry.method === 0
      ? data.slice()
      : await inflateRaw(data, entry.uncompressedSize);

  if (raw.length !== entry.uncompressedSize) {
    throw new ZipError(
      `${entry.name}: inflated to ${raw.length} bytes, but the archive says ` +
        `${entry.uncompressedSize}. The archive is probably damaged.`,
    );
  }
  if (crc32(raw) !== entry.crc) {
    throw new ZipError(
      `${entry.name} failed its checksum, so the archive is damaged. Try it again.`,
    );
  }

  const base = entry.name.split("/").pop() ?? entry.name;
  return { name: base || "rom.gb", bytes: raw };
}

/**
 * Read a ROM out of a file, transparently unpacking an archive.
 *
 * The name is the archive member's filename, not the archive's. Saves from
 * before they were keyed by content hash were filed under the ROM's name, and
 * `App` still looks those up by this name.
 */
export async function readRomFromFile(file: File): Promise<ZippedRom> {
  const bytes = new Uint8Array(await file.arrayBuffer());
  if (looksLikeZip(bytes)) {
    return readRomFromZip(bytes);
  }
  // A bare file gets the same cap as an archive's entry: anything larger than
  // any cartridge is not a ROM, whatever its name says.
  if (bytes.length > MAX_ROM_BYTES) {
    throw new ZipError(
      `${file.name} is larger than any Game Boy cartridge, so it is not a ROM.`,
    );
  }
  return { name: file.name, bytes };
}
