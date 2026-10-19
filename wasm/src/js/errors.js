// The error the bridge throws (see `src/error.rs` for where each one comes
// from). It is an ordinary `Error`, so `message` and `stack` work as usual,
// plus two fields:
//
// - `code`: a stable dotted name to branch on, such as "rom.bad-checksum".
// - `details`: the values the message was built from, such as { size: 16 }.

export class EngineError extends Error {
  /**
   * @param {string} code
   * @param {string} message
   * @param {Array<[string, number | string]>} entries
   */
  constructor(code, message, entries) {
    super(message);
    this.name = "EngineError";
    this.code = code;
    this.details = Object.fromEntries(entries);
  }
}
