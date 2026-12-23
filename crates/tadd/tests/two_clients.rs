//! Integration test: two clients attached to one session both receive frame events.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tadd_proto::*;

struct Client {
    stream: UnixStream,
    reader: BufReader<UnixStream>,
    next_id: u64,
}

impl Client {
    fn connect(sock: &PathBuf) -> Self {
        let stream = UnixStream::connect(sock).expect("connect");
        stream
            .set_read_timeout(Some(Duration::from_millis(200)))
            .expect("timeout");
        let reader = BufReader::new(stream.try_clone().expect("clone"));
        Client {
            stream,
            reader,
            next_id: 0,
        }
    }

    fn send(&mut self, method: &str, params: Value) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        let req = Req {
            id,
            method: method.to_string(),
            params,
        };
        let mut line = serde_json::to_string(&req).expect("encode");
        line.push('\n');
        self.stream.write_all(line.as_bytes()).expect("write");
        self.stream.flush().ok();
        id
    }

    fn read_line_timeout(&mut self, timeout: Duration) -> Option<Value> {
        let start = Instant::now();
        let mut line = String::new();
        loop {
            line.clear();
            match self.reader.read_line(&mut line) {
                Ok(0) => return None,
                Ok(_) => {
                    let t = line.trim();
                    if t.is_empty() {
                        continue;
                    }
                    if let Ok(v) = serde_json::from_str::<Value>(t) {
                        return Some(v);
                    }
                }
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    if start.elapsed() >= timeout {
                        return None;
                    }
                }
                Err(_) => return None,
            }
        }
    }

    /// Send a request and wait for the matching response (events are collected).
    fn call(&mut self, method: &str, params: Value, timeout: Duration) -> Value {
        let id = self.send(method, params);
        let start = Instant::now();
        while start.elapsed() < timeout {
            if let Some(v) = self.read_line_timeout(timeout.saturating_sub(start.elapsed())) {
                if v.get("event").is_some() {
                    continue;
                }
                if v.get("id").and_then(|x| x.as_u64()) == Some(id) {
                    return v;
                }
            }
        }
        panic!("timeout waiting for response to {method}");
    }
}

struct Daemon {
    child: Child,
    sock: PathBuf,
    dir: PathBuf,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn start_daemon() -> Daemon {
    let dir = std::env::temp_dir().join(format!("tadd-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    let sock = dir.join("tadd.sock");
    let child = Command::new(env!("CARGO_BIN_EXE_tadd"))
        .arg("--socket")
        .arg(&sock)
        .arg("--no-main")
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn tadd");
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(5) {
        if sock.exists() && UnixStream::connect(&sock).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(sock.exists(), "daemon socket did not appear");
    Daemon { child, sock, dir }
}

fn frame_text(v: &Value) -> Option<String> {
    let data = v.get("data")?.clone();
    let frame: Frame = serde_json::from_value(data).ok()?;
    Some(frame.text())
}

fn wait_frame_contains(c: &mut Client, needle: &str, timeout: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if let Some(v) = c.read_line_timeout(Duration::from_millis(200)) {
            if v.get("event").and_then(|e| e.as_str()) == Some("frame") {
                if let Some(t) = frame_text(&v) {
                    if t.contains(needle) {
                        return true;
                    }
                }
            }
        }
    }
    false
}

#[test]
fn two_clients_receive_frames_and_server_survives_bad_input() {
    let d = start_daemon();
    let mut setup = Client::connect(&d.sock);

    // Errors do not crash the daemon.
    let bad = setup.call("no.such.method", json!({}), Duration::from_secs(2));
    assert_eq!(bad["ok"], Value::Bool(false));
    assert!(bad["error"].as_str().unwrap_or("").contains("unknown"));

    let r = setup.call(
        "session.new",
        json!({"name": "t1", "shell": "/bin/sh", "cols": 80, "rows": 24}),
        Duration::from_secs(3),
    );
    assert_eq!(r["ok"], Value::Bool(true), "session.new failed: {r}");
    assert_eq!(r["data"]["session"], "t1");

    // Two independent connections attach to the same session.
    let mut a = Client::connect(&d.sock);
    let mut b = Client::connect(&d.sock);
    let ra = a.call(
        "attach",
        json!({"session": "t1", "cols": 80, "rows": 24}),
        Duration::from_secs(3),
    );
    assert_eq!(ra["ok"], Value::Bool(true), "attach A: {ra}");
    // S1: attach returns AttachResult {frame: pane 0, world} and never resizes.
    let att_a: AttachResult =
        serde_json::from_value(ra["data"].clone()).expect("attach A data is AttachResult");
    assert_eq!(att_a.frame.pane, 0);
    let world_a = att_a.world.expect("attach must return the world");
    assert_eq!(world_a.session, "t1");
    assert_eq!(world_a.panes.len(), 1);
    assert_eq!((world_a.panes[0].cols, world_a.panes[0].rows), (80, 24));
    assert_eq!(world_a.focus, Some(0));
    assert_eq!(world_a.camera.zoom, 1.0);

    // A client window size must NOT resize the pane: canvas geometry is authoritative.
    let rb = b.call(
        "attach",
        json!({"session": "t1", "cols": 132, "rows": 43}),
        Duration::from_secs(3),
    );
    assert_eq!(rb["ok"], Value::Bool(true), "attach B: {rb}");
    let att_b: AttachResult =
        serde_json::from_value(rb["data"].clone()).expect("attach B data is AttachResult");
    assert_eq!((att_b.frame.cols, att_b.frame.rows), (80, 24));
    let listed = setup.call("session.list", json!({}), Duration::from_secs(2));
    let sessions: Vec<SessionInfo> =
        serde_json::from_value(listed["data"]["sessions"].clone()).expect("session.list");
    let t1 = sessions.iter().find(|s| s.name == "t1").expect("t1 listed");
    assert_eq!(
        (t1.cols, t1.rows),
        (80, 24),
        "attach resized the session pane"
    );
    assert_eq!(t1.panes, 1);

    // While both are attached, another connection can snapshot without blocking.
    let snap = setup.call(
        "snapshot",
        json!({"session": "t1", "scrollback": false}),
        Duration::from_secs(2),
    );
    assert_eq!(snap["ok"], Value::Bool(true));

    // Send input through a third connection.
    let mut ctl = Client::connect(&d.sock);
    let inp = ctl.call(
        "input",
        json!({"session": "t1", "data": b"echo TWO-MARKER\r".to_vec()}),
        Duration::from_secs(2),
    );
    assert_eq!(inp["ok"], Value::Bool(true), "input: {inp}");

    // Both attached clients must receive frame events showing the marker.
    assert!(
        wait_frame_contains(&mut a, "TWO-MARKER", Duration::from_secs(5)),
        "client A did not receive frame with marker"
    );
    assert!(
        wait_frame_contains(&mut b, "TWO-MARKER", Duration::from_secs(5)),
        "client B did not receive frame with marker"
    );

    // Detach A; B still gets events, A does not receive new frames anymore.
    let det = a.call("detach", json!({"session": "t1"}), Duration::from_secs(2));
    assert_eq!(det["ok"], Value::Bool(true));

    let inp2 = ctl.call(
        "input",
        json!({"session": "t1", "data": b"echo AFTER-DETACH\r".to_vec()}),
        Duration::from_secs(2),
    );
    assert_eq!(inp2["ok"], Value::Bool(true));
    assert!(
        wait_frame_contains(&mut b, "AFTER-DETACH", Duration::from_secs(5)),
        "client B did not receive frame after A detached"
    );
    // A reads whatever was already in flight; it must never see AFTER-DETACH.
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(600) {
        if let Some(v) = a.read_line_timeout(Duration::from_millis(100)) {
            if v.get("event").and_then(|e| e.as_str()) == Some("frame") {
                if let Some(t) = frame_text(&v) {
                    assert!(
                        !t.contains("AFTER-DETACH"),
                        "detached client A kept receiving frames"
                    );
                }
            }
        }
    }

    // wait --contains with a timeout that expires returns ok:true, matched:false.
    let w = setup.call(
        "wait",
        json!({"session": "t1", "contains": "NEVER-THERE", "timeout_ms": 200}),
        Duration::from_secs(3),
    );
    assert_eq!(w["ok"], Value::Bool(true), "wait: {w}");
    assert_eq!(w["data"]["matched"], Value::Bool(false));
    assert_eq!(w["data"]["reason"], "timeout");
}
