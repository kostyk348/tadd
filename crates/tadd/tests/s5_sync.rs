//! Integration test for S5 part A: DECSET 2026 synchronized output.
//!
//! While a pane has `ESC[?2026h` active the daemon must not publish `frame`
//! events for that pane; when `ESC[?2026l` arrives it publishes exactly one
//! current frame. `snapshot`/`attach` always return the live screen.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tadd_proto::{Frame, Snapshot};

// ---------------------------------------------------------------- client

struct Client {
    stream: UnixStream,
    reader: BufReader<UnixStream>,
    next_id: u64,
}

impl Client {
    fn connect(sock: &Path) -> Self {
        let stream = UnixStream::connect(sock).expect("connect");
        stream
            .set_read_timeout(Some(Duration::from_millis(100)))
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
        let req = json!({"id": id, "method": method, "params": params});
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

    /// Send a request and wait for its response; push events found on the way
    /// into `events` (so a subscribed connection never loses a frame).
    fn call(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
        events: &mut Vec<Value>,
    ) -> Value {
        let id = self.send(method, params);
        let start = Instant::now();
        while start.elapsed() < timeout {
            let rem = timeout.saturating_sub(start.elapsed());
            if let Some(v) = self.read_line_timeout(rem.max(Duration::from_millis(1))) {
                if v.get("event").is_some() {
                    events.push(v);
                    continue;
                }
                if v.get("id").and_then(|x| x.as_u64()) == Some(id) {
                    return v;
                }
            }
        }
        panic!("timeout waiting for response to {method}");
    }

    fn drain_events(&mut self, dur: Duration, events: &mut Vec<Value>) {
        let start = Instant::now();
        while start.elapsed() < dur {
            let rem = dur.saturating_sub(start.elapsed());
            if let Some(v) = self.read_line_timeout(rem.min(Duration::from_millis(40))) {
                events.push(v);
            }
        }
    }
}

// ---------------------------------------------------------------- daemon

struct Daemon {
    child: Child,
    dir: PathBuf,
    sock: PathBuf,
}

impl Daemon {
    fn start(dir: PathBuf, args: &[&str]) -> Self {
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let sock = dir.join("tadd.sock");
        let state = dir.join("world.json");
        let child = Command::new(env!("CARGO_BIN_EXE_tadd"))
            .arg("--socket")
            .arg(&sock)
            .arg("--state")
            .arg(&state)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn tadd");
        let d = Daemon { child, dir, sock };
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            if d.sock.exists() && UnixStream::connect(&d.sock).is_ok() {
                return d;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("daemon socket {} did not appear", d.sock.display());
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            unsafe {
                libc::kill(self.child.id() as i32, libc::SIGTERM);
            }
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(3) {
                if self.child.try_wait().ok().flatten().is_some() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

// ---------------------------------------------------------------- helpers

fn tmp_dir(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!("tadd-s5-{tag}-{}", std::process::id()))
}

fn frame_text(data: &Value) -> String {
    serde_json::from_value::<Frame>(data.clone())
        .expect("Frame")
        .text()
}

/// Frame payloads of `frame` events for one pane, in arrival order.
fn frames_for_pane(events: &[Value], pane: u32) -> Vec<Value> {
    events
        .iter()
        .filter(|v| v.get("event").and_then(|e| e.as_str()) == Some("frame"))
        .filter_map(|v| v.get("data").cloned())
        .filter(|d| d.get("pane").and_then(|p| p.as_u64()) == Some(pane as u64))
        .collect()
}

fn input(ctl: &mut Client, data: &[u8]) {
    let r = ctl.call(
        "input",
        json!({"session": "t1", "pane": 0, "data": data.to_vec()}),
        Duration::from_secs(2),
        &mut Vec::new(),
    );
    assert_eq!(r["ok"], Value::Bool(true), "input: {r}");
}

// ---------------------------------------------------------------- test

#[test]
fn s5_mode2026_defers_frame_events_until_release() {
    let dir = tmp_dir("sync");
    let d = Daemon::start(dir, &["--no-main"]);
    let mut events: Vec<Value> = Vec::new();

    let mut ctl = Client::connect(&d.sock);
    let r = ctl.call(
        "session.new",
        json!({"name": "t1", "shell": "/bin/sh", "cols": 80, "rows": 24}),
        Duration::from_secs(3),
        &mut events,
    );
    assert_eq!(r["ok"], Value::Bool(true), "session.new: {r}");

    // Subscriber: the attach response comes first, then `frame` events.
    let mut sub = Client::connect(&d.sock);
    let mut sub_events: Vec<Value> = Vec::new();
    let r = sub.call(
        "attach",
        json!({"session": "t1", "cols": 80, "rows": 24}),
        Duration::from_secs(3),
        &mut sub_events,
    );
    assert_eq!(r["ok"], Value::Bool(true), "attach: {r}");
    assert!(r["data"]["frame"].is_object(), "attach frame: {}", r["data"]);

    // Quiet the tty echo and wait for a marker that is not in the command text
    // (`REA''DY` only becomes READY once the shell runs printf).
    input(&mut ctl, b"stty -echo; printf 'REA''DY\\n'\r");
    let r = ctl.call(
        "wait",
        json!({"session": "t1", "pane": 0, "contains": "READY", "timeout_ms": 5000}),
        Duration::from_secs(8),
        &mut events,
    );
    assert_eq!(r["data"]["matched"], Value::Bool(true), "shell prompt: {r}");
    // Let any frames from the prompt/setup phase arrive; they carry no markers.
    sub.drain_events(Duration::from_millis(150), &mut sub_events);

    // Enter synchronized output, print SLOW-A1, hold the frame for 500 ms,
    // print SLOW-A2 and leave synchronized output. Then `sleep 20` so the
    // shell prints no prompt (no extra frame) while the test inspects events.
    // Markers are split as `'SLOW-''A1'` so the command line text can never
    // match them (belt and braces on top of `stty -echo`).
    input(
        &mut ctl,
        b"printf '\\033[?2026h'; printf %s 'SLOW-''A1'; sleep 0.5; \
          printf %s 'SLOW-''A2'; printf '\\033[?2026l'; sleep 20\r",
    );

    // 1. snapshot must show the live mid-sync screen (SLOW-A1, not yet SLOW-A2).
    let mut saw_mid_snapshot = false;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let r = ctl.call(
            "snapshot",
            json!({"session": "t1", "pane": 0, "scrollback": false}),
            Duration::from_secs(2),
            &mut events,
        );
        assert_eq!(r["ok"], Value::Bool(true), "snapshot: {r}");
        let snap: Snapshot = serde_json::from_value(r["data"].clone()).expect("Snapshot");
        let text = snap.frame.text();
        if text.contains("SLOW-A1") {
            assert!(
                !text.contains("SLOW-A2"),
                "SLOW-A2 already on screen: the mid-sync window was missed"
            );
            saw_mid_snapshot = true;
            break;
        }
        sub.drain_events(Duration::from_millis(20), &mut sub_events);
    }
    assert!(saw_mid_snapshot, "snapshot never showed SLOW-A1");

    // 2. No `frame` event may carry the mid-sync screen: every frame that has
    //    SLOW-A1 must already have SLOW-A2 (published after the release).
    let mid_frames: Vec<String> = frames_for_pane(&sub_events, 0)
        .iter()
        .map(frame_text)
        .filter(|t| t.contains("SLOW-A1"))
        .collect();
    assert!(
        mid_frames.is_empty(),
        "{} frame event(s) published while 2026 was active",
        mid_frames.len()
    );

    // 3. After ESC[?2026l exactly one frame arrives with the current screen.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut released: Option<String> = None;
    while Instant::now() < deadline {
        for f in frames_for_pane(&sub_events, 0) {
            let t = frame_text(&f);
            if t.contains("SLOW-A1") && t.contains("SLOW-A2") {
                released = Some(t);
                break;
            }
        }
        if released.is_some() {
            break;
        }
        sub.drain_events(Duration::from_millis(40), &mut sub_events);
    }
    assert!(
        released.is_some(),
        "no frame event after ESC[?2026l ({} frame events seen)",
        frames_for_pane(&sub_events, 0).len()
    );
    // Catch any straggler frame that would contradict "exactly one".
    sub.drain_events(Duration::from_millis(150), &mut sub_events);

    let all: Vec<String> = frames_for_pane(&sub_events, 0)
        .iter()
        .map(frame_text)
        .collect();
    let with_a1: Vec<&String> = all.iter().filter(|t| t.contains("SLOW-A1")).collect();
    assert_eq!(
        with_a1.len(),
        1,
        "expected exactly one frame for the released screen, got {} (total frames: {})",
        with_a1.len(),
        all.len()
    );
    assert!(
        with_a1[0].contains("SLOW-A2"),
        "released frame lacks SLOW-A2: {:?}",
        with_a1[0]
    );
}
