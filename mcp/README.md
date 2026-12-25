# spelpojk-mcp

A headless [MCP](https://modelcontextprotocol.io) server over the core, for
AI agents that play games or hunt emulation bugs. It speaks MCP over stdio.

Claude Code picks it up from the repository's `.mcp.json`:

```json
{
  "mcpServers": {
    "spelpojk": {
      "command": "cargo",
      "args": ["run", "--quiet", "--package", "spelpojk-mcp"]
    }
  }
}
```

## Tools

| Tool | What it does |
|---|---|
| `start_game` | Load a ROM into a named session, replacing its game. Resumes the session's battery file. |
| `reset` | Cold-boot the session's ROM; battery RAM and save-state slots are kept. |
| `input` | The only tool that advances time: plays a schedule of button presses and waits, as parallel lanes. Can stop early at a PC, a magic breakpoint, or a memory condition (`until`), and check a memory condition per action (`verify`); the server never interprets addresses. Can capture a PNG per frame. Autosaves to slot 0 afterwards. |
| `screenshot` | The last completed frame as a PNG in the temp directory. |
| `read_memory`, `write_memory` | Up to `0x400` bytes through the bus. |
| `serial` | Drain serial output (test ROMs report there). |
| `save_state`, `load_state`, `list_states` | Numbered slots 0-9. |
| `info`, `dump` | System mode, frame counters, mapper state; CPU registers. |
| `list_sessions`, `close_session` | Several games can run at once, each in its own named session. |

Every tool takes an optional `session` (default `"default"`). Files sit
beside the ROM, named by the session's scope (default `agent`):
`<rom>-agent.sav` for the battery and `<rom>-agent.ss0` to `.ss9` for save
states. An empty scope shares the desktop player's `<rom>.sav`.

Runs are deterministic: the emulator only moves inside `input`, so the
same schedule from the same state gives the same frames.
