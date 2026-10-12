//! End-to-end smoke test: spawn the `spelpojk-mcp` binary, speak JSON-RPC over
//! stdio, and drive every tool against a real ROM.
//!
//! Uses Blargg's `halt_bug.gb`: the core boots it, runs a handful of
//! frames, and the ROM then turns the LCD off as its own test design, so
//! frame stepping is asserted to advance through the LCD-on frames.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};

use serde_json::{Value, json};

fn smoke_rom() -> String {
  let path = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../core/tests/roms/blargg/halt_bug.gb"
  );
  let canonical = std::fs::canonicalize(path).expect("smoke ROM present");
  canonical.to_str().unwrap().to_string()
}

struct Client {
  child: Child,
  out: BufReader<std::process::ChildStdout>,
  next_id: u64,
}

impl Client {
  fn spawn() -> Self {
    let mut child = Command::new(env!("CARGO_BIN_EXE_spelpojk-mcp"))
      .stdin(Stdio::piped())
      .stdout(Stdio::piped())
      .stderr(Stdio::null())
      .spawn()
      .expect("spawn spelpojk-mcp");
    let out = BufReader::new(child.stdout.take().unwrap());
    Self {
      child,
      out,
      next_id: 1,
    }
  }

  fn send(&mut self, msg: &Value) {
    let mut line = serde_json::to_string(msg).unwrap();
    line.push('\n');
    self
      .child
      .stdin
      .as_mut()
      .unwrap()
      .write_all(line.as_bytes())
      .unwrap();
    self.child.stdin.as_mut().unwrap().flush().unwrap();
  }

  /// Send a request and return the `result` of the matching response,
  /// skipping notifications.
  fn request(&mut self, method: &str, params: &Value) -> Value {
    let id = self.next_id;
    self.next_id += 1;
    self.send(
      &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
    );
    loop {
      let mut line = String::new();
      let n = self
        .out
        .read_line(&mut line)
        .expect("read from spelpojk-mcp stdout");
      assert_ne!(n, 0, "spelpojk-mcp closed stdout");
      let v: Value =
        serde_json::from_str(line.trim()).expect("valid JSON-RPC line");
      if v.get("id").and_then(Value::as_u64) == Some(id) {
        assert!(v.get("error").is_none(), "{method} error: {v}");
        return v.get("result").cloned().unwrap();
      }
    }
  }

  /// Call a tool and parse its first content item as JSON.
  fn call(&mut self, name: &str, arguments: &Value) -> Value {
    let result = self
      .request("tools/call", &json!({"name": name, "arguments": arguments}));
    assert!(
      result.get("isError").and_then(Value::as_bool) != Some(true),
      "tool {name} failed: {result}"
    );
    let text = result["content"][0]["text"].as_str().unwrap_or_default();
    serde_json::from_str(text).unwrap_or(Value::String(text.to_string()))
  }

  /// Call a tool whose result content is plain text (not JSON).
  fn call_text(&mut self, name: &str, arguments: &Value) -> String {
    let result = self
      .request("tools/call", &json!({"name": name, "arguments": arguments}));
    assert!(
      result.get("isError").and_then(Value::as_bool) != Some(true),
      "tool {name} failed: {result}"
    );
    result["content"][0]["text"].as_str().unwrap().to_string()
  }

  /// Call a tool expected to fail with a JSON-RPC error; returns the message.
  fn call_expect_error(&mut self, name: &str, arguments: &Value) -> String {
    let id = self.next_id;
    self.next_id += 1;
    self.send(&json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": name, "arguments": arguments}}));
    loop {
      let mut line = String::new();
      let n = self
        .out
        .read_line(&mut line)
        .expect("read from spelpojk-mcp stdout");
      assert_ne!(n, 0, "spelpojk-mcp closed stdout");
      let v: Value =
        serde_json::from_str(line.trim()).expect("valid JSON-RPC line");
      if v.get("id").and_then(Value::as_u64) == Some(id) {
        let err = v
          .get("error")
          .unwrap_or_else(|| panic!("expected {name} to error, got: {v}"));
        return err["message"].as_str().unwrap_or_default().to_string();
      }
    }
  }
}

impl Drop for Client {
  fn drop(&mut self) {
    let _ = self.child.kill();
    let _ = self.child.wait();
  }
}

#[test]
fn drives_every_tool_over_stdio() {
  let rom = smoke_rom();

  let mut c = Client::spawn();

  // Handshake.
  let init = c.request(
    "initialize",
    &json!({
      "protocolVersion": "2025-03-26",
      "capabilities": {},
      "clientInfo": {"name": "smoke", "version": "0"}
    }),
  );
  assert_eq!(init["serverInfo"]["name"], "spelpojk");
  c.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));

  // Every tool is advertised.
  let tools = c.request("tools/list", &json!({}));
  let names: Vec<&str> = tools["tools"]
    .as_array()
    .unwrap()
    .iter()
    .map(|t| t["name"].as_str().unwrap())
    .collect();
  for expected in [
    "start_game",
    "reset",
    "info",
    "input",
    "screenshot",
    "read_memory",
    "write_memory",
    "serial",
    "save_state",
    "load_state",
    "list_states",
    "battery_save",
    "battery_load",
    "dump",
  ] {
    assert!(
      names.contains(&expected),
      "missing tool {expected} in {names:?}"
    );
  }

  // Boot the ROM.
  let started = c.call("start_game", &json!({"rom": rom}));
  assert_eq!(started["mode"], "Cgb");
  assert_eq!(started["mapper"], "MBC1");

  // Advance with no input: a wait-only lane. halt_bug.gb runs ~4 frames
  // with the LCD on, then switches it off as its own test design.
  let waited = c.call("input", &json!({"actions": [[{"frames": 10}]]}));
  assert!(
    waited["frames_completed"].as_u64().unwrap() >= 4,
    "input wait: {waited}"
  );
  assert_eq!(waited["frames"], 10);
  assert_eq!(waited["stopped_by"], "end");

  // Serial drains cleanly (this ROM emits nothing).
  let serial = c.call("serial", &json!({}));
  assert_eq!(serial["bytes"], 0);

  // Poke through the bus, peek it back.
  c.call(
    "write_memory",
    &json!({"address": 0xC000, "data": [0x2A, 0xFF]}),
  );
  let read = c.call("read_memory", &json!({"address": 0xC000, "length": 2}));
  assert_eq!(read["hex"], "2a ff");

  // A Start press at frame grain, then a bounded run.
  let pressed = c.call(
    "input",
    &json!({"actions": [[{"button": "start", "frames": 2}]]}),
  );
  assert_eq!(pressed["pressed"][0]["frame"], 0);
  assert_eq!(pressed["pressed"][0]["buttons"][0], "Start");
  assert_eq!(pressed["released"][0]["frame"], 2);
  let bounded = c.call("input", &json!({"actions": [[{"frames": 5}]]}));
  assert_eq!(bounded["stopped_by"], "end");
  assert_eq!(bounded["frames"], 5);

  // Save states round-trip.
  let saved = c.call("save_state", &json!({"key": "s1"}));
  assert!(saved["bytes"].as_u64().unwrap() > 0);
  assert_eq!(c.call("list_states", &json!({}))["keys"][0], "s1");
  assert_eq!(c.call_text("load_state", &json!({"key": "s1"})), "s1");

  // No battery on this cart: battery_save must report a clean error.
  let battery_err =
    c.call_expect_error("battery_save", &json!({"path": format!("{rom}.sav")}));
  assert!(
    battery_err.contains("battery"),
    "battery_save error: {battery_err}"
  );

  // Screenshot writes a PNG to the temp dir and returns its path; dump
  // reports registers.
  let shot = c.call("screenshot", &json!({}));
  let png = std::fs::read(shot["path"].as_str().unwrap()).unwrap();
  assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));
  let dump = c.call("dump", &json!({}));
  assert!(dump["pc"].as_u64().unwrap() > 0);

  // Reset cold-boots: PC back at $0100, frame counter reset.
  let info = c.call("reset", &json!({}));
  assert_eq!(info["frames_completed"], 0);
  let dump = c.call("dump", &json!({}));
  assert_eq!(dump["pc"], 0x0100);

  // Capture writes a PNG per frame run.
  let rec_dir = std::env::temp_dir().join("mcp-spelpojk-smoke-frames");
  let rec = c.call(
    "input",
    &json!({"actions": [[{"frames": 3}]], "capture": rec_dir}),
  );
  assert_eq!(rec["frames"], 3);
  assert!(rec_dir.join("frame-0002.png").exists());
}
