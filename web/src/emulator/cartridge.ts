/**
 * What a ROM's header says, for the library. The header is read by the core
 * (through the wasm bridge), so the library and the engine agree on it.
 */
import initWasm, {
  inspectRom,
  type CartridgeInfo as WasmCartridgeInfo,
} from "spelpojk-wasm";

export interface CartridgeInfo {
  title: string;
  /** `dmg`: the original Game Boy only. `cgb`: Game Boy Color, also on the original. `cgb-only`. */
  color: "dmg" | "cgb" | "cgb-only";
  /** The memory controller: `ROM`, `MBC1`, `MBC5`, ... */
  mapper: string;
  romBytes: number;
  ramBytes: number;
  battery: boolean;
  rtc: boolean;
  rumble: boolean;
}

/** The wasm module is instantiated once, however many reads ask for it. */
let ready: ReturnType<typeof initWasm> | undefined;

/**
 * True for the engine's refusal of a ROM: an `EngineError` whose code is a
 * `rom.*` name. Anything else thrown by the bridge is a failure, not a verdict.
 */
function isRomRefusal(cause: unknown): boolean {
  return (
    typeof cause === "object" &&
    cause !== null &&
    "code" in cause &&
    typeof cause.code === "string" &&
    cause.code.startsWith("rom.")
  );
}

/**
 * The header of a ROM, or null when the engine would not boot it. Reads
 * nothing but the header, so it is cheap enough to run for every ROM in the
 * library. A failure other than the engine's refusal (a wasm trap, say) is
 * rethrown, so it is not mistaken for a file that is not a ROM.
 */
export async function readCartridge(
  rom: Uint8Array,
): Promise<CartridgeInfo | null> {
  ready ??= initWasm();
  await ready;
  let info: WasmCartridgeInfo;
  try {
    info = inspectRom(rom);
  } catch (cause) {
    if (isRomRefusal(cause)) {
      return null;
    }
    throw cause;
  }
  try {
    const color = info.color;
    return {
      title: info.title,
      color: color === "cgb" || color === "cgb-only" ? color : "dmg",
      mapper: info.mapper,
      romBytes: info.romBytes,
      ramBytes: info.ramBytes,
      battery: info.battery,
      rtc: info.rtc,
      rumble: info.rumble,
    };
  } finally {
    info.free();
  }
}
