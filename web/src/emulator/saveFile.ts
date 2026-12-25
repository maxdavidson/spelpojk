/**
 * Battery saves as files, in the format emulators share: the cartridge's RAM,
 * and after it the clock's footer on a cartridge with a clock.
 */

/**
 * The clock footer's lengths. The core reads and writes the 48-byte one. The
 * 44-byte one is older, with a shorter timestamp: the core takes the RAM before
 * it and leaves the clock alone.
 */
const FOOTER_BYTES = [48, 44];

/**
 * Whether a file of this length can be a save for a cartridge with this much RAM.
 * The core would load any length, cut short or filled with zeros, so a file for
 * another game has to be caught here.
 */
export function isSaveLength(length: number, ramBytes: number): boolean {
  return (
    length > 0 &&
    (length === ramBytes ||
      FOOTER_BYTES.some((footer) => length === ramBytes + footer))
  );
}

/** Hand a file to the browser to download. */
export function downloadFile(name: string, bytes: ArrayBuffer): void {
  const url = URL.createObjectURL(
    new Blob([bytes], { type: "application/octet-stream" }),
  );
  const link = document.createElement("a");
  link.href = url;
  link.download = name;
  link.click();
  // The download reads the URL after this call returns, so it is released later.
  window.setTimeout(() => URL.revokeObjectURL(url), 60_000);
}
