//! Integration tests: spawn the real `tadd-mcp` binary against a mock tadd
//! daemon (a UnixListener in a temp dir) and drive it over stdio.
#![allow(dead_code)]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_tadd-mcp");

// ------------------------------------------------------------ temp dir

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!(
            "tadd-mcp-{}-{}-{}",
            tag,
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ------------------------------------------------------------ mock daemon

fn frame_json(session: &str, pane: u32, lines: &[&str], cols: u16, rows: u16) -> Value {
    let mut cells = Vec::new();
    for r in 0..rows as usize {
        let text = lines.get(r).copied().unwrap_or("");
        let chars: Vec<char> = text.chars().collect();
        for c in 0..cols as usize {
            let ch = chars.get(c).copied().unwrap_or(' ');
            cells.push(json!({"ch": ch.to_string(), "fg": 0, "bg": 0, "a": 0}));
        }
    }
    json!({
        "session": session, "pane": pane, "cols": cols, "rows": rows,
        "cursor": [2, 1], "cursor_visible": true, "title": "sh",
        "alt": false, "app_cursor_keys": false, "bracketed_paste": false,
        "seq": 7, "scrollback_len": 2, "cells": cells
    })
}

fn world_json(session: &str, panes: &[(u32, i32, i32)], broadcast: &[u32]) -> Value {
    let list: Vec<Value> = panes
        .iter()
        .map(|(id, x, y)| {
            json!({
                "id": id, "x": x, "y": y, "cols": 80, "rows": 24,
                "title": "sh", "shell": "/bin/sh", "cwd": null, "argv": null,
                "alive": true, "exit_code": null, "attention": false, "cpu_pct": 0.0
            })
        })
        .collect();
    json!({
        "session": session, "panes": list,
        "camera": {"x": 0.0, "y": 0.0, "zoom": 1.0},
        "focus": panes.first().map(|p| p.0),
        "bookmarks": [], "broadcast": broadcast
    })
}

fn respond(method: &str, params: &Value, id: u64) -> Value {
    let ok = |data: Value| json!({"id": id, "ok": true, "data": data});
    let err = |msg: &str| json!({"id": id, "ok": false, "error": msg});
    let session = params
        .get("session")
        .and_then(|v| v.as_str())
        .unwrap_or("main");
    let pane = params.get("pane").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    match method {
        "session.list" => ok(json!({"sessions": [
            {"name": "main", "cols": 80, "rows": 24, "alive": true, "pid": 4242, "shell": "/bin/sh", "title": "sh", "panes": 1},
            {"name": "work", "cols": 100, "rows": 30, "alive": false, "pid": 5151, "shell": "/bin/fish", "title": "fish", "panes": 3}
        ]})),
        "world.get" => {
            if session == "missing" {
                err("no such session: missing")
            } else {
                ok(world_json(session, &[(0, 0, 0), (1, 80, 0)], &[]))
            }
        }
        "input" => ok(json!({})),
        "wait" => {
            let has_contains = params.get("contains").and_then(|v| v.as_str()).is_some();
            let lines = ["$ echo HELLO-42", "HELLO-42", "$"];
            let f = frame_json(session, pane, &lines, 40, 4);
            ok(json!({
                "matched": has_contains,
                "reason": if has_contains { "contains" } else { "idle" },
                "frame": f
            }))
        }
        "snapshot" => {
            let scrollback = params
                .get("scrollback")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let mut f = frame_json(session, pane, &["$ echo HELLO-42", "HELLO-42", "$"], 40, 4);
            f["links"] = json!([
                {"row": 1, "col": 0, "len": 8, "uri": "https://example.org/mcp"}
            ]);
            if scrollback {
                ok(json!({
                    "frame": f,
                    "scrollback": [],
                    "scrollback_text": "OLD-1\nOLD-2\n$ echo HELLO-42\nHELLO-42\n$"
                }))
            } else {
                ok(json!({"frame": f, "scrollback": [], "scrollback_text": ""}))
            }
        }
        "search" => {
            let q = params.get("query").and_then(|v| v.as_str()).unwrap_or("");
            if q.is_empty() {
                return err("empty query");
            }
            ok(json!({
                "matches": [
                    {"pane": 0, "line": 3, "text": format!("echo {q}"), "scrollback": true},
                    {"pane": 0, "line": 5, "text": q, "scrollback": false}
                ],
                "total": 2
            }))
        }
        "blocks.list" => {
            if session == "missing" {
                return err("no such session: missing");
            }
            ok(json!({
                "blocks": [
                    {"id": "p0-b3", "pane": 0, "cmd": "echo HELLO-42", "cwd": "/tmp", "exit_code": 0, "started_ms": 1000, "ended_ms": 1012, "duration_ms": 12, "running": false, "output_lines": 1},
                    {"id": "p1-b0", "pane": 1, "cmd": "false", "cwd": null, "exit_code": 1, "started_ms": 900, "ended_ms": 905, "duration_ms": 5, "running": false, "output_lines": 0}
                ],
                "total": 2
            }))
        }
        "block.get" => {
            let id = params.get("id").and_then(|v| v.as_str()).unwrap_or("");
            if id == "p0-b3" {
                ok(json!({
                    "id": "p0-b3", "pane": 0, "cmd": "echo HELLO-42", "cwd": "/tmp",
                    "exit_code": 0, "started_ms": 1000, "ended_ms": 1012,
                    "duration_ms": 12, "running": false, "output_lines": 1,
                    "output": "HELLO-42"
                }))
            } else {
                err(&format!("no such block: {id}"))
            }
        }
        "split" | "pane.new" | "pane.undelete" => {
            let new_id = if method == "pane.new" { 2 } else { 1 };
            let w = world_json(session, &[(0, 0, 0), (new_id, 80, 0)], &[]);
            ok(json!({"pane": new_id, "world": w}))
        }
        "pane.focus" => ok(world_json(session, &[(0, 0, 0), (1, 80, 0)], &[])),
        "pane.close" => ok(world_json(session, &[(0, 0, 0)], &[])),
        "resize" => {
            let cols = params.get("cols").and_then(|v| v.as_u64()).unwrap_or(80) as u16;
            let rows = params.get("rows").and_then(|v| v.as_u64()).unwrap_or(24) as u16;
            let f = frame_json(session, pane, &["$"], cols, rows);
            ok(json!({"frame": f}))
        }
        "broadcast.set" => {
            let panes: Vec<u32> = params
                .get("panes")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_u64().map(|n| n as u32))
                        .collect()
                })
                .unwrap_or_default();
            ok(world_json(session, &[(0, 0, 0), (1, 80, 0)], &panes))
        }
        other => err(&format!("unknown method: {other}")),
    }
}

fn handle_conn(stream: UnixStream, log: &Arc<Mutex<Vec<(String, Value)>>>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let mut reader = match stream.try_clone() {
        Ok(s) => BufReader::new(s),
        Err(_) => return,
    };
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let req: Value = match serde_json::from_str(line.trim()) {
        Ok(v) => v,
        Err(_) => return,
    };
    let method = req
        .get("method")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let params = req.get("params").cloned().unwrap_or(Value::Null);
    let id = req.get("id").and_then(|v| v.as_u64()).unwrap_or(1);
    log.lock().unwrap().push((method.clone(), params.clone()));

    let mut out = stream;
    // Push noise before the response: the client must skip events and
    // non-JSON lines until it sees id == 1.
    if matches!(method.as_str(), "snapshot" | "wait" | "search" | "world.get") {
        let evt = json!({"event": "layout", "data": {"session": "main"}});
        let _ = writeln!(out, "{evt}");
        let _ = writeln!(out, "this line is not json");
        let _ = writeln!(out);
    }
    let resp = respond(&method, &params, id);
    let _ = writeln!(out, "{resp}");
    let _ = out.flush();
}

struct MockDaemon {
    _dir: TempDir,
    sock: PathBuf,
    log: Arc<Mutex<Vec<(String, Value)>>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl MockDaemon {
    fn start(tag: &str) -> Self {
        let dir = TempDir::new(tag);
        let sock = dir.path().join("tadd.sock");
        let listener = UnixListener::bind(&sock).expect("bind mock daemon socket");
        listener.set_nonblocking(true).unwrap();
        let log: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (log2, stop2) = (log.clone(), stop.clone());
        let handle = thread::spawn(move || {
            while !stop2.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => handle_conn(stream, &log2),
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2))
                    }
                    Err(_) => break,
                }
            }
        });
        MockDaemon {
            _dir: dir,
            sock,
            log,
            stop,
            handle: Some(handle),
        }
    }

    fn calls(&self) -> Vec<(String, Value)> {
        self.log.lock().unwrap().clone()
    }

    fn methods(&self) -> Vec<String> {
        self.calls().into_iter().map(|(m, _)| m).collect()
    }

    fn last_params(&self, method: &str) -> Option<Value> {
        self.calls()
            .into_iter()
            .rev()
            .find(|(m, _)| m == method)
            .map(|(_, p)| p)
    }
}

impl Drop for MockDaemon {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        let _ = std::fs::remove_file(&self.sock);
    }
}

// ------------------------------------------------------------ MCP client

struct Mcp {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
}

impl Mcp {
    fn spawn(sock: &Path) -> Self {
        let mut child = Command::new(BIN)
            .arg("--socket")
            .arg(sock)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn tadd-mcp");
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Mcp {
            child,
            stdin: Some(stdin),
            stdout,
        }
    }

    fn send_raw(&mut self, line: &str) {
        let stdin = self.stdin.as_mut().expect("stdin still open");
        stdin.write_all(line.as_bytes()).unwrap();
        stdin.write_all(b"\n").unwrap();
        stdin.flush().unwrap();
    }

    fn send(&mut self, v: &Value) {
        self.send_raw(&v.to_string());
    }

    fn recv(&mut self) -> Value {
        let mut line = String::new();
        let n = self.stdout.read_line(&mut line).expect("read response");
        assert!(n > 0, "tadd-mcp closed stdout unexpectedly");
        serde_json::from_str(line.trim())
            .unwrap_or_else(|e| panic!("invalid JSON from tadd-mcp: {e}: {line:?}"))
    }

    fn request(&mut self, v: Value) -> Value {
        self.send(&v);
        self.recv()
    }

    fn close_stdin(&mut self) {
        self.stdin.take();
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn call(id: u64, name: &str, arguments: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": {"name": name, "arguments": arguments}
    })
}

fn text_of(resp: &Value) -> String {
    resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("no content[0].text in {resp}"))
        .to_string()
}

fn data_bytes(params: &Value) -> Vec<u8> {
    params["data"]
        .as_array()
        .unwrap_or_else(|| panic!("input params without data array: {params}"))
        .iter()
        .map(|v| v.as_u64().expect("byte value") as u8)
        .collect()
}

fn tmp_socket_path(tag: &str) -> (TempDir, PathBuf) {
    let d = TempDir::new(tag);
    let sock = d.path().join("absent.sock");
    (d, sock)
}

// ------------------------------------------------------------ tests

#[test]
fn initialize_and_ping() {
    let mock = MockDaemon::start("init");
    let mut mcp = Mcp::spawn(&mock.sock);

    let r = mcp.request(json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "it", "version": "0"}}
    }));
    assert_eq!(r["jsonrpc"], "2.0");
    assert_eq!(r["id"], 1);
    assert_eq!(r["result"]["protocolVersion"], "2024-11-05");
    assert_eq!(r["result"]["capabilities"]["tools"], json!({}));
    assert_eq!(r["result"]["serverInfo"]["name"], "tadd-mcp");
    assert_eq!(r["result"]["serverInfo"]["version"], "0.1.0");

    // No protocolVersion in the request -> default "2025-06-18".
    let r = mcp.request(json!({"jsonrpc": "2.0", "id": 2, "method": "initialize", "params": {}}));
    assert_eq!(r["result"]["protocolVersion"], "2025-06-18");

    // A notification produces no response; the next response is for ping.
    mcp.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    let r = mcp.request(json!({"jsonrpc": "2.0", "id": 3, "method": "ping"}));
    assert_eq!(r["id"], 3);
    assert_eq!(r["result"], json!({}));
    assert!(r.get("error").is_none());
}

#[test]
fn tools_list_has_15_valid_tools() {
    let mock = MockDaemon::start("list");
    let mut mcp = Mcp::spawn(&mock.sock);

    let r = mcp.request(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}));
    let tools = r["result"]["tools"].as_array().expect("tools array");
    let mut names: Vec<&str> = tools
        .iter()
        .map(|t| t["name"].as_str().expect("tool name"))
        .collect();
    names.sort_unstable();
    let mut expected = vec![
        "tadd_list_sessions",
        "tadd_world",
        "tadd_snapshot",
        "tadd_run",
        "tadd_send_keys",
        "tadd_pane_new",
        "tadd_split",
        "tadd_focus",
        "tadd_pane_close",
        "tadd_pane_resize",
        "tadd_search",
        "tadd_broadcast",
        "tadd_undelete",
        "tadd_blocks",
        "tadd_block",
    ];
    expected.sort_unstable();
    assert_eq!(names, expected);
    assert_eq!(tools.len(), 15);

    for t in tools {
        let name = t["name"].as_str().unwrap();
        let desc = t["description"].as_str().unwrap_or("");
        assert!(!desc.is_empty(), "{name}: empty description");
        let schema = &t["inputSchema"];
        assert_eq!(schema["type"], "object", "{name}: schema type");
        assert!(
            schema["required"].is_array(),
            "{name}: required must be an array"
        );
        let props = schema["properties"]
            .as_object()
            .unwrap_or_else(|| panic!("{name}: properties must be an object"));
        for (pk, pv) in props {
            assert!(pv["type"].is_string(), "{name}.{pk}: property type missing");
        }
        if let Some(req) = schema["required"].as_array() {
            for k in req {
                let k = k.as_str().unwrap();
                assert!(props.contains_key(k), "{name}: required `{k}` not in properties");
            }
        }
    }
    // Spot-check required lists.
    let tool = |n: &str| tools_by_name(&r, n);
    for (name, req) in [
        ("tadd_run", vec!["command"]),
        ("tadd_search", vec!["query"]),
        ("tadd_broadcast", vec!["panes"]),
        ("tadd_split", vec!["dir"]),
        ("tadd_focus", vec!["pane"]),
        ("tadd_pane_close", vec!["pane"]),
        ("tadd_pane_resize", vec!["pane", "cols", "rows"]),
        ("tadd_send_keys", vec!["text"]),
        ("tadd_block", vec!["id"]),
    ] {
        let t = tool(name);
        let mut got: Vec<String> = t["inputSchema"]["required"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();
        got.sort();
        let mut want: Vec<String> = req.iter().map(|s| s.to_string()).collect();
        want.sort();
        assert_eq!(got, want, "{name}: required");
    }
    for name in ["tadd_world", "tadd_snapshot", "tadd_pane_new", "tadd_undelete", "tadd_list_sessions", "tadd_blocks"] {
        let t = tool(name);
        assert_eq!(t["inputSchema"]["required"], json!([]), "{name}: required should be []");
    }
}

fn tools_by_name(list_resp: &Value, name: &str) -> Value {
    list_resp["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == name)
        .unwrap_or_else(|| panic!("tool {name} not listed"))
        .clone()
}

#[test]
fn world_call_uses_default_and_custom_session() {
    let mock = MockDaemon::start("world");
    let mut mcp = Mcp::spawn(&mock.sock);

    let r = mcp.request(call(1, "tadd_world", json!({})));
    assert_eq!(r["result"]["isError"], false);
    let text = text_of(&r);
    assert!(text.contains("session: main"), "text: {text}");
    assert!(text.contains("panes: 2"), "text: {text}");
    assert!(text.contains("pane 0: x=0 y=0 80x24 alive=true"), "text: {text}");
    let json_start = text.find('{').expect("world JSON in text");
    let world: Value = serde_json::from_str(&text[json_start..]).expect("pretty World JSON");
    assert_eq!(world["session"], "main");
    assert_eq!(world["panes"].as_array().unwrap().len(), 2);
    assert_eq!(mock.last_params("world.get").unwrap()["session"], "main");

    let r = mcp.request(call(2, "tadd_world", json!({"session": "work"})));
    assert_eq!(r["result"]["isError"], false);
    assert!(text_of(&r).contains("session: work"));
    assert_eq!(mock.last_params("world.get").unwrap()["session"], "work");

    // Daemon error -> isError:true with the daemon's message.
    let r = mcp.request(call(3, "tadd_world", json!({"session": "missing"})));
    assert_eq!(r["result"]["isError"], true);
    assert!(text_of(&r).contains("no such session: missing"));
}

#[test]
fn run_call_sends_command_and_waits_for_contains() {
    let mock = MockDaemon::start("run");
    let mut mcp = Mcp::spawn(&mock.sock);

    let r = mcp.request(call(
        1,
        "tadd_run",
        json!({"command": "echo HELLO-42", "wait_contains": "HELLO-42"}),
    ));
    assert_eq!(r["result"]["isError"], false);
    let text = text_of(&r);
    let out: Value = serde_json::from_str(&text).expect("tadd_run returns JSON");
    assert_eq!(out["matched"], true);
    assert_eq!(out["reason"], "contains");
    assert!(out["text"].as_str().unwrap().contains("HELLO-42"));

    let input = mock.last_params("input").expect("input call");
    assert_eq!(input["session"], "main");
    assert_eq!(input["pane"], 0);
    assert_eq!(String::from_utf8(data_bytes(&input)).unwrap(), "echo HELLO-42\r");

    let wait = mock.last_params("wait").expect("wait call");
    assert_eq!(wait["session"], "main");
    assert_eq!(wait["pane"], 0);
    assert_eq!(wait["contains"], "HELLO-42");
    assert_eq!(wait["timeout_ms"], 10000);
    assert!(wait.get("idle_ms").is_none(), "no idle_ms with contains: {wait}");
    assert_eq!(mock.methods(), vec!["input", "wait"]);
}

#[test]
fn run_call_defaults_to_idle_400_and_passes_overrides() {
    let mock = MockDaemon::start("run-idle");
    let mut mcp = Mcp::spawn(&mock.sock);

    let r = mcp.request(call(1, "tadd_run", json!({"command": "sleep 1"})));
    assert_eq!(r["result"]["isError"], false);
    let out: Value = serde_json::from_str(&text_of(&r)).unwrap();
    assert_eq!(out["matched"], false);
    assert_eq!(out["reason"], "idle");
    assert!(out["text"].as_str().unwrap().contains("HELLO-42"));

    let wait = mock.last_params("wait").unwrap();
    assert!(wait.get("contains").is_none());
    assert_eq!(wait["idle_ms"], 400);
    assert_eq!(wait["timeout_ms"], 10000);

    let r = mcp.request(call(
        2,
        "tadd_run",
        json!({"session": "work", "pane": 1, "command": "x", "idle_ms": 50, "timeout_ms": 1234}),
    ));
    assert_eq!(r["result"]["isError"], false);
    let wait = mock.last_params("wait").unwrap();
    assert_eq!(wait["session"], "work");
    assert_eq!(wait["pane"], 1);
    assert_eq!(wait["idle_ms"], 50);
    assert_eq!(wait["timeout_ms"], 1234);
    let input = mock.last_params("input").unwrap();
    assert_eq!(input["session"], "work");
    assert_eq!(input["pane"], 1);
    assert_eq!(String::from_utf8(data_bytes(&input)).unwrap(), "x\r");
}

#[test]
fn snapshot_plain_scrollback_and_pane() {
    let mock = MockDaemon::start("snap");
    let mut mcp = Mcp::spawn(&mock.sock);

    let r = mcp.request(call(1, "tadd_snapshot", json!({})));
    assert_eq!(r["result"]["isError"], false);
    let plain = text_of(&r);
    assert!(plain.contains("$ echo HELLO-42"), "plain: {plain:?}");
    assert!(plain.contains("HELLO-42"));
    assert!(!plain.contains("OLD-1"), "no scrollback in plain snapshot");
    let p = mock.last_params("snapshot").unwrap();
    assert_eq!(p["session"], "main");
    assert_eq!(p["pane"], 0);
    assert_eq!(p["scrollback"], false);

    let r = mcp.request(call(2, "tadd_snapshot", json!({"scrollback": true, "pane": 1})));
    assert_eq!(r["result"]["isError"], false);
    let sb = text_of(&r);
    assert!(sb.starts_with("OLD-1\nOLD-2"), "scrollback text: {sb:?}");
    assert!(sb.contains("HELLO-42"));
    let p = mock.last_params("snapshot").unwrap();
    assert_eq!(p["pane"], 1);
    assert_eq!(p["scrollback"], true);

    // links: false (default) appends no links section.
    assert!(!plain.contains("--- links ---"), "links section leaked: {plain:?}");
    assert!(!sb.contains("--- links ---"), "links section leaked: {sb:?}");

    // links: true appends the OSC 8 section from frame.links.
    let r = mcp.request(call(3, "tadd_snapshot", json!({"links": true})));
    assert_eq!(r["result"]["isError"], false);
    let linked = text_of(&r);
    assert!(linked.contains("HELLO-42"), "linked snapshot lost screen: {linked:?}");
    assert!(
        linked.contains("--- links ---\nrow 1 col 0 len 8 https://example.org/mcp"),
        "links section: {linked:?}"
    );
    let p = mock.last_params("snapshot").unwrap();
    assert_eq!(p["scrollback"], false);
    assert_eq!(p["pane"], 0);
}

#[test]
fn search_call_formats_matches_and_passes_filters() {
    let mock = MockDaemon::start("search");
    let mut mcp = Mcp::spawn(&mock.sock);

    let r = mcp.request(call(1, "tadd_search", json!({"query": "HELLO-42"})));
    assert_eq!(r["result"]["isError"], false);
    let text = text_of(&r);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines,
        vec![
            "pane 0 line 3 [SB] echo HELLO-42",
            "pane 0 line 5 HELLO-42",
            "matches: 2 (total 2)"
        ]
    );
    let p = mock.last_params("search").unwrap();
    assert_eq!(p["query"], "HELLO-42");
    assert_eq!(p["session"], "main");
    assert!(p.get("pane").is_none());
    assert!(p.get("limit").is_none());

    let r = mcp.request(call(
        2,
        "tadd_search",
        json!({"session": "work", "query": "zz", "pane": 1, "limit": 10}),
    ));
    assert_eq!(r["result"]["isError"], false);
    let p = mock.last_params("search").unwrap();
    assert_eq!(p["session"], "work");
    assert_eq!(p["pane"], 1);
    assert_eq!(p["limit"], 10);

    // Empty query is refused by the daemon -> isError with its message.
    let r = mcp.request(call(3, "tadd_search", json!({"query": ""})));
    assert_eq!(r["result"]["isError"], true);
    assert!(text_of(&r).contains("empty query"));
}

#[test]
fn all_15_tools_reach_expected_daemon_methods() {
    let mock = MockDaemon::start("all");
    let mut mcp = Mcp::spawn(&mock.sock);

    let mut id = 0u64;
    let mut do_call = |mcp: &mut Mcp, name: &str, args: Value| -> Value {
        id += 1;
        let r = mcp.request(call(id, name, args));
        assert!(r.get("error").is_none(), "{name}: protocol error {r}");
        assert_eq!(r["result"]["isError"], false, "{name}: {r}");
        assert_eq!(r["result"]["content"][0]["type"], "text");
        r
    };

    let r = do_call(&mut mcp, "tadd_list_sessions", json!({}));
    let t = text_of(&r);
    assert!(t.lines().next().unwrap().starts_with("NAME"));
    assert!(t.contains("main") && t.contains("80x24"));
    assert!(t.contains("work") && t.contains("fish"));

    do_call(&mut mcp, "tadd_world", json!({}));
    do_call(&mut mcp, "tadd_snapshot", json!({}));
    do_call(&mut mcp, "tadd_run", json!({"command": "echo hi"}));
    do_call(&mut mcp, "tadd_send_keys", json!({"text": "abc"}));
    let r = do_call(&mut mcp, "tadd_pane_new", json!({"cols": 60, "rows": 20, "cwd": "/tmp"}));
    assert_eq!(text_of(&r), "pane 2 x=80 y=0 cols=80 rows=24");
    let r = do_call(&mut mcp, "tadd_split", json!({"dir": "right"}));
    assert_eq!(text_of(&r), "pane 1 x=80 y=0 cols=80 rows=24");
    let r = do_call(&mut mcp, "tadd_focus", json!({"pane": 1}));
    assert_eq!(text_of(&r), "focused pane 0");
    let r = do_call(&mut mcp, "tadd_pane_close", json!({"pane": 1}));
    assert_eq!(text_of(&r), "closed pane 1; panes left: 1");
    let r = do_call(&mut mcp, "tadd_pane_resize", json!({"pane": 0, "cols": 100, "rows": 30}));
    assert_eq!(text_of(&r), "pane 0 resized to 100x30");
    do_call(&mut mcp, "tadd_search", json!({"query": "HELLO-42"}));
    let r = do_call(&mut mcp, "tadd_broadcast", json!({"panes": [1, 2]}));
    assert_eq!(text_of(&r), "broadcast: [1, 2]");
    let r = do_call(&mut mcp, "tadd_undelete", json!({}));
    assert_eq!(text_of(&r), "pane 1 x=80 y=0 cols=80 rows=24");
    let r = do_call(&mut mcp, "tadd_blocks", json!({}));
    let bt = text_of(&r);
    assert_eq!(
        bt.lines().collect::<Vec<_>>(),
        vec![
            "p0-b3  pane 0  exit 0  12ms  echo HELLO-42",
            "p1-b0  pane 1  exit 1  5ms  false",
            "blocks: 2 (total 2)",
        ]
    );
    let r = do_call(&mut mcp, "tadd_block", json!({"id": "p0-b3"}));
    let card = text_of(&r);
    assert!(card.contains("id: p0-b3\n"), "card: {card}");
    assert!(card.contains("cmd: echo HELLO-42\n"), "card: {card}");
    assert!(card.contains("exit: 0\n"), "card: {card}");
    assert!(card.contains("--- output ---\nHELLO-42\n"), "card: {card}");

    assert_eq!(
        mock.methods(),
        vec![
            "session.list",
            "world.get",
            "snapshot",
            "input",
            "wait",
            "input",
            "pane.new",
            "split",
            "pane.focus",
            "pane.close",
            "resize",
            "search",
            "broadcast.set",
            "pane.undelete",
            "blocks.list",
            "block.get",
        ]
    );

    // Argument pass-through for the block tools.
    let r = do_call(&mut mcp, "tadd_blocks", json!({"session": "work", "pane": 1, "limit": 5}));
    assert!(text_of(&r).starts_with("p0-b3  pane 0"), "blocks text: {}", text_of(&r));
    let bp = mock.last_params("blocks.list").unwrap();
    assert_eq!(bp["session"], "work");
    assert_eq!(bp["pane"], 1);
    assert_eq!(bp["limit"], 5);

    // Unknown block -> daemon error isError.
    let r = mcp.request(call(90, "tadd_block", json!({"id": "p9-b9"})));
    assert_eq!(r["result"]["isError"], true);
    assert!(text_of(&r).contains("no such block: p9-b9"));
    // Missing/empty id -> invalid arguments.
    let r = mcp.request(call(91, "tadd_block", json!({})));
    assert!(r.get("error").is_some() || r["result"]["isError"] == true, "resp: {r}");
    let r = mcp.request(call(92, "tadd_block", json!({"id": "  "})));
    assert!(r.get("error").is_some() || r["result"]["isError"] == true, "resp: {r}");
    let r = mcp.request(call(93, "tadd_blocks", json!({"limit": 0})));
    assert!(r.get("error").is_some() || r["result"]["isError"] == true, "resp: {r}");
    // Daemon error from blocks.list.
    let r = mcp.request(call(94, "tadd_blocks", json!({"session": "missing"})));
    assert_eq!(r["result"]["isError"], true);
    assert!(text_of(&r).contains("no such session: missing"));

    // Argument pass-through details.
    let split = mock.last_params("split").unwrap();
    assert_eq!(split["near"], 0, "split near defaults to 0: {split}");
    assert_eq!(split["dir"], "right");
    assert_eq!(split["session"], "main");

    let newp = mock.last_params("pane.new").unwrap();
    assert_eq!(newp["cols"], 60);
    assert_eq!(newp["rows"], 20);
    assert_eq!(newp["cwd"], "/tmp");
    assert!(newp.get("x").is_none() && newp.get("argv").is_none());

    let send = mock.last_params("input").unwrap();
    assert_eq!(String::from_utf8(data_bytes(&send)).unwrap(), "abc", "send_keys adds no Enter");

    let close = mock.last_params("pane.close").unwrap();
    assert_eq!(close["pane"], 1);

    let resize = mock.last_params("resize").unwrap();
    assert_eq!(resize["cols"], 100);
    assert_eq!(resize["rows"], 30);

    let bc = mock.last_params("broadcast.set").unwrap();
    assert_eq!(bc["panes"], json!([1, 2]));

    let und = mock.last_params("pane.undelete").unwrap();
    assert_eq!(und["session"], "main");
    assert!(und.get("pane").is_none());

    // Empty broadcast list disables broadcast.
    let r = do_call(&mut mcp, "tadd_broadcast", json!({"panes": []}));
    assert_eq!(text_of(&r), "broadcast: off");

    // split with explicit near/session/cwd; undelete with explicit pane;
    // pane_new with argv; send_keys/run with pane.
    let r = mcp.request(call(
        100,
        "tadd_split",
        json!({"session": "work", "near": 2, "dir": "down", "cwd": "/var", "shell": "/bin/sh", "cols": 40, "rows": 10}),
    ));
    assert_eq!(r["result"]["isError"], false);
    let split = mock.last_params("split").unwrap();
    assert_eq!(split["session"], "work");
    assert_eq!(split["near"], 2);
    assert_eq!(split["dir"], "down");
    assert_eq!(split["cwd"], "/var");
    assert_eq!(split["shell"], "/bin/sh");
    assert_eq!(split["cols"], 40);
    assert_eq!(split["rows"], 10);

    let r = mcp.request(call(101, "tadd_undelete", json!({"pane": 4, "session": "work"})));
    assert_eq!(r["result"]["isError"], false);
    let und = mock.last_params("pane.undelete").unwrap();
    assert_eq!(und["pane"], 4);
    assert_eq!(und["session"], "work");

    let r = mcp.request(call(102, "tadd_pane_new", json!({"argv": ["/bin/sh", "-c", "echo hi"]})));
    assert_eq!(r["result"]["isError"], false);
    let newp = mock.last_params("pane.new").unwrap();
    assert_eq!(newp["argv"], json!(["/bin/sh", "-c", "echo hi"]));

    let r = mcp.request(call(103, "tadd_send_keys", json!({"pane": 3, "text": "\u{3}"})));
    assert_eq!(r["result"]["isError"], false);
    let send = mock.last_params("input").unwrap();
    assert_eq!(send["pane"], 3);
    assert_eq!(data_bytes(&send), vec![3u8]);
}

#[test]
fn unknown_method_and_unknown_tool() {
    let mock = MockDaemon::start("unknown");
    let mut mcp = Mcp::spawn(&mock.sock);

    let r = mcp.request(json!({"jsonrpc": "2.0", "id": 1, "method": "resources/list"}));
    assert_eq!(r["error"]["code"], -32601);
    assert!(r.get("result").is_none());
    assert!(mock.calls().is_empty(), "unknown method never hits the daemon");

    let r = mcp.request(call(2, "tadd_dance", json!({})));
    assert_eq!(r["result"]["isError"], true);
    assert!(text_of(&r).contains("unknown tool: tadd_dance"));
    assert!(mock.calls().is_empty(), "unknown tool never hits the daemon");

    // Still alive.
    let r = mcp.request(json!({"jsonrpc": "2.0", "id": 3, "method": "ping"}));
    assert_eq!(r["result"], json!({}));
}

#[test]
fn malformed_messages_do_not_kill_the_server() {
    let mock = MockDaemon::start("malformed");
    let mut mcp = Mcp::spawn(&mock.sock);

    // Broken JSON -> -32700, id null.
    mcp.send_raw("{this is not json");
    let r = mcp.recv();
    assert_eq!(r["error"]["code"], -32700);
    assert!(r["id"].is_null());

    // Truncated JSON.
    mcp.send_raw(r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"tadd_"#);
    let r = mcp.recv();
    assert_eq!(r["error"]["code"], -32700);

    // Non-object JSON and missing method.
    mcp.send_raw("[1, 2, 3]");
    assert_eq!(mcp.recv()["error"]["code"], -32600);
    mcp.send_raw(r#"{"jsonrpc":"2.0","id":9}"#);
    let r = mcp.recv();
    assert_eq!(r["error"]["code"], -32600);
    assert_eq!(r["id"], 9);

    // Bad params -> -32602.
    for raw in [
        r#"{"jsonrpc":"2.0","id":10,"method":"initialize","params":[1]}"#,
        r#"{"jsonrpc":"2.0","id":11,"method":"tools/call","params":[]}"#,
        r#"{"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"arguments":{}}}"#,
        r#"{"jsonrpc":"2.0","id":13,"method":"tools/call","params":{"name":7}}"#,
        r#"{"jsonrpc":"2.0","id":14,"method":"tools/call","params":{"name":"tadd_world","arguments":3}}"#,
        r#"{"jsonrpc":"2.0","id":15,"method":"tools/call","params":{"name":"tadd_run","arguments":{}}}"#,
        r#"{"jsonrpc":"2.0","id":16,"method":"tools/call","params":{"name":"tadd_run","arguments":{"command":5}}}"#,
        r#"{"jsonrpc":"2.0","id":17,"method":"tools/call","params":{"name":"tadd_pane_resize","arguments":{"pane":0,"cols":0,"rows":24}}}"#,
        r#"{"jsonrpc":"2.0","id":18,"method":"tools/call","params":{"name":"tadd_pane_resize","arguments":{"pane":0,"cols":-1,"rows":24}}}"#,
        r#"{"jsonrpc":"2.0","id":19,"method":"tools/call","params":{"name":"tadd_broadcast","arguments":{"panes":[1,"x"]}}}"#,
        r#"{"jsonrpc":"2.0","id":20,"method":"tools/call","params":{"name":"tadd_pane_new","arguments":{"argv":"ls"}}}"#,
    ] {
        mcp.send_raw(raw);
        let r = mcp.recv();
        assert_eq!(r["error"]["code"], -32602, "line: {raw} -> {r}");
    }

    // Notifications (even odd ones) never produce output; ping answers next.
    mcp.send_raw(r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":1}}"#);
    mcp.send_raw(r#"{"jsonrpc":"2.0","method":"totally/unknown/notification"}"#);
    let r = mcp.request(json!({"jsonrpc": "2.0", "id": "last", "method": "ping"}));
    assert_eq!(r["id"], "last");
    assert_eq!(r["result"], json!({}));

    // And tools still work after all of this.
    let r = mcp.request(call(21, "tadd_world", json!({})));
    assert_eq!(r["result"]["isError"], false);
}

#[test]
fn daemon_down_is_reported_as_tool_error_and_server_survives() {
    let (_d, sock) = tmp_socket_path("down");
    let mut mcp = Mcp::spawn(&sock);

    let r = mcp.request(call(1, "tadd_world", json!({})));
    assert_eq!(r["result"]["isError"], true);
    let text = text_of(&r);
    assert!(text.contains("not reachable"), "text: {text}");
    assert!(text.contains("absent.sock"));

    let r = mcp.request(call(2, "tadd_run", json!({"command": "echo hi"})));
    assert_eq!(r["result"]["isError"], true);
    assert!(text_of(&r).contains("not reachable"));

    let r = mcp.request(json!({"jsonrpc": "2.0", "id": 3, "method": "ping"}));
    assert_eq!(r["result"], json!({}));

    // Clean exit on stdin EOF.
    mcp.close_stdin();
    let status = mcp.child.wait().expect("wait for tadd-mcp");
    assert!(status.success(), "tadd-mcp exit status: {status}");
}

#[test]
fn help_lists_arguments_and_all_tools() {
    let out = Command::new(BIN).arg("--help").output().expect("run --help");
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("--socket"), "help: {text}");
    assert!(text.contains("TADD_SOCK"));
    assert!(text.contains("XDG_RUNTIME_DIR"));
    for name in [
        "tadd_list_sessions",
        "tadd_world",
        "tadd_snapshot",
        "tadd_run",
        "tadd_send_keys",
        "tadd_pane_new",
        "tadd_split",
        "tadd_focus",
        "tadd_pane_close",
        "tadd_pane_resize",
        "tadd_search",
        "tadd_broadcast",
        "tadd_undelete",
        "tadd_blocks",
        "tadd_block",
    ] {
        assert!(text.contains(name), "help misses {name}");
    }

    let out = Command::new(BIN).arg("--bogus").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("unknown argument"));

    let out = Command::new(BIN).arg("--socket").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("--socket"));
}

#[test]
fn env_tadd_sock_is_honoured() {
    let mock = MockDaemon::start("env");
    let mut child = Command::new(BIN)
        .env("TADD_SOCK", &mock.sock)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn tadd-mcp with TADD_SOCK");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    stdin
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"tadd_world\",\"arguments\":{}}}\n")
        .unwrap();
    stdin.flush().unwrap();
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let r: Value = serde_json::from_str(line.trim()).unwrap();
    assert_eq!(r["result"]["isError"], false, "response: {r}");
    assert!(r["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("session: main"));
    drop(stdin);
    let _ = child.wait();
    assert_eq!(mock.methods(), vec!["world.get"]);
}
