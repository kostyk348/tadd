//! Integration tests for the S1 world of panes (docs/S1.md):
//! layout/frame fan-out to two clients, split geometry, move/resize,
//! attention/focus, close, exit codes, stats and world persistence.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tadd_proto::*;

// ---------------------------------------------------------------- client

struct Client {
    stream: UnixStream,
    reader: BufReader<UnixStream>,
    next_id: u64,
    events: Vec<Value>,
}

impl Client {
    fn connect(sock: &Path) -> Self {
        let stream = UnixStream::connect(sock).expect("connect");
        stream
            .set_read_timeout(Some(Duration::from_millis(200)))
            .expect("timeout");
        let reader = BufReader::new(stream.try_clone().expect("clone"));
        Client {
            stream,
            reader,
            next_id: 0,
            events: Vec::new(),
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

    /// Send a request and wait for the matching response; push events aside.
    fn call(&mut self, method: &str, params: Value, timeout: Duration) -> Value {
        let id = self.send(method, params);
        let start = Instant::now();
        while start.elapsed() < timeout {
            if let Some(v) = self.read_line_timeout(timeout.saturating_sub(start.elapsed())) {
                if v.get("event").is_some() {
                    self.events.push(v);
                    continue;
                }
                if v.get("id").and_then(|x| x.as_u64()) == Some(id) {
                    return v;
                }
            }
        }
        panic!("timeout waiting for response to {method}");
    }

    fn take_event(&mut self, kind: &str, pred: &dyn Fn(&Value) -> bool) -> Option<Value> {
        let pos = self.events.iter().position(|v| {
            v.get("event").and_then(|e| e.as_str()) == Some(kind)
                && pred(v.get("data").unwrap_or(&Value::Null))
        })?;
        Some(self.events.remove(pos))
    }

    /// Wait for an event of `kind` whose `data` satisfies `pred` (buffered events first).
    fn wait_event(
        &mut self,
        kind: &str,
        pred: impl Fn(&Value) -> bool,
        timeout: Duration,
    ) -> Option<Value> {
        if let Some(v) = self.take_event(kind, &pred) {
            return Some(v);
        }
        let start = Instant::now();
        while start.elapsed() < timeout {
            if let Some(v) = self.read_line_timeout(Duration::from_millis(100)) {
                if v.get("event").and_then(|e| e.as_str()) == Some(kind)
                    && pred(v.get("data").unwrap_or(&Value::Null))
                {
                    return Some(v);
                }
                self.events.push(v);
                if let Some(v) = self.take_event(kind, &pred) {
                    return Some(v);
                }
            }
        }
        None
    }
}

// ---------------------------------------------------------------- daemon

struct Daemon {
    child: Child,
    dir: PathBuf,
    sock: PathBuf,
    state: PathBuf,
}

fn spawn_tadd(sock: &Path, state: &Path, args: &[&str]) -> Child {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_tadd"));
    cmd.arg("--socket")
        .arg(sock)
        .arg("--state")
        .arg(state)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.spawn().expect("spawn tadd")
}

impl Daemon {
    fn start(dir: PathBuf, args: &[&str]) -> Self {
        let _ = std::fs::remove_dir_all(&dir);
        Daemon::start_existing(dir, args)
    }

    /// Start in an existing directory, keeping any state file on disk.
    fn start_existing(dir: PathBuf, args: &[&str]) -> Self {
        std::fs::create_dir_all(&dir).expect("mkdir");
        let sock = dir.join("tadd.sock");
        let state = dir.join("world.json");
        let child = spawn_tadd(&sock, &state, args);
        let mut d = Daemon {
            child,
            dir,
            sock,
            state,
        };
        d.wait_ready();
        d
    }

    fn wait_ready(&mut self) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            if self.sock.exists() && UnixStream::connect(&self.sock).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("daemon socket {} did not appear", self.sock.display());
    }

    fn stop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            unsafe {
                libc::kill(self.child.id() as i32, libc::SIGTERM);
            }
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(3) {
                if self.child.try_wait().ok().flatten().is_some() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    fn restart(&mut self, args: &[&str]) {
        self.stop();
        self.child = spawn_tadd(&self.sock, &self.state, args);
        self.wait_ready();
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.stop();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

// ---------------------------------------------------------------- helpers

fn ok(v: &Value) -> &Value {
    assert_eq!(v["ok"], Value::Bool(true), "rpc failed: {v}");
    v.get("data").unwrap_or(&Value::Null)
}

fn world_of(v: &Value) -> World {
    serde_json::from_value(ok(v).clone()).expect("World")
}

fn pane<'a>(w: &'a World, id: u32) -> Option<&'a PaneInfo> {
    w.panes.iter().find(|p| p.id == id)
}

fn poll_world(
    c: &mut Client,
    timeout: Duration,
    pred: impl Fn(&World) -> bool,
) -> Option<World> {
    let start = Instant::now();
    loop {
        let w = world_of(&c.call("world.get", json!({"session": "t1"}), Duration::from_secs(2)));
        if pred(&w) {
            return Some(w);
        }
        if start.elapsed() >= timeout {
            return None;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

fn world_from_event(v: &Value) -> World {
    serde_json::from_value(v["data"].clone()).expect("World event data")
}

// ---------------------------------------------------------------- tests

#[test]
fn s1_world_layout_geometry_focus_close() {
    let dir = std::env::temp_dir().join(format!("tadd-s1a-{}", std::process::id()));
    let d = Daemon::start(dir, &["--no-main"]);
    let mut setup = Client::connect(&d.sock);

    // Errors are ok:false and never kill the daemon.
    let bad = setup.call("no.such.method", json!({}), Duration::from_secs(2));
    assert_eq!(bad["ok"], Value::Bool(false));
    assert!(bad["error"].as_str().unwrap_or("").contains("unknown"));
    let bad = setup.call("world.get", json!({"session": "nope"}), Duration::from_secs(2));
    assert_eq!(bad["ok"], Value::Bool(false));
    assert!(bad["error"].as_str().unwrap_or("").contains("no such session"));

    let r = setup.call(
        "session.new",
        json!({"name": "t1", "shell": "/bin/sh", "cols": 80, "rows": 24}),
        Duration::from_secs(3),
    );
    assert_eq!(r["ok"], Value::Bool(true), "session.new: {r}");
    let bad = setup.call(
        "pane.focus",
        json!({"session": "t1", "pane": 9}),
        Duration::from_secs(2),
    );
    assert_eq!(bad["ok"], Value::Bool(false));
    assert!(
        bad["error"].as_str().unwrap_or("").contains("no such pane"),
        "{bad}"
    );

    // Two attached clients: AttachResult carries frame(pane 0) + world; no resize.
    let mut a = Client::connect(&d.sock);
    let mut b = Client::connect(&d.sock);
    let ra = a.call(
        "attach",
        json!({"session": "t1", "cols": 120, "rows": 40}),
        Duration::from_secs(3),
    );
    let att_a: AttachResult = serde_json::from_value(ra["data"].clone()).expect("attach A");
    assert_eq!(att_a.frame.pane, 0);
    let w = att_a.world.expect("attach A must return the world");
    assert_eq!(w.panes.len(), 1);
    assert_eq!((w.panes[0].cols, w.panes[0].rows), (80, 24));
    assert_eq!(w.focus, Some(0));
    assert!(w.broadcast.is_empty(), "fresh world has no broadcast set");
    let rb = b.call("attach", json!({"session": "t1"}), Duration::from_secs(3));
    assert_eq!(rb["ok"], Value::Bool(true), "attach B: {rb}");

    // pane.new: split right of pane 0 → x = 0+80+1 = 81, y = 0, same size.
    let r = setup.call(
        "pane.new",
        json!({"session": "t1", "near": 0, "dir": "right"}),
        Duration::from_secs(3),
    );
    let pn: PaneNewResult = serde_json::from_value(ok(&r).clone()).expect("PaneNewResult");
    assert_eq!(pn.pane, 1);
    let p1 = pane(&pn.world, 1).expect("pane 1 in world");
    assert_eq!((p1.x, p1.y, p1.cols, p1.rows), (81, 0, 80, 24));
    assert_eq!(pn.world.focus, Some(1), "new pane is focused by default");

    // Both clients receive layout (2 panes) and the initial frame of pane 1.
    for (name, c) in [("A", &mut a), ("B", &mut b)] {
        let lay = c
            .wait_event(
                "layout",
                |d| {
                    serde_json::from_value::<World>(d.clone())
                        .map(|w| w.panes.len() == 2 && w.focus == Some(1))
                        .unwrap_or(false)
                },
                Duration::from_secs(3),
            )
            .unwrap_or_else(|| panic!("client {name} got no layout with 2 panes"));
        assert_eq!(world_from_event(&lay).panes.len(), 2);
        let fr = c
            .wait_event(
                "frame",
                |d| {
                    serde_json::from_value::<Frame>(d.clone())
                        .map(|f| f.pane == 1 && f.cols == 80 && f.rows == 24)
                        .unwrap_or(false)
                },
                Duration::from_secs(3),
            )
            .unwrap_or_else(|| panic!("client {name} got no initial frame for pane 1"));
        let fr: Frame = serde_json::from_value(fr["data"].clone()).expect("Frame");
        assert_eq!(fr.session, "t1");
    }

    // split down from pane 1 → x = 81, y = 0+24+1 = 25
    let r = setup.call(
        "split",
        json!({"session": "t1", "near": 1, "dir": "down"}),
        Duration::from_secs(3),
    );
    let pn: PaneNewResult = serde_json::from_value(ok(&r).clone()).expect("split");
    assert_eq!(pn.pane, 2);
    let p2 = pane(&pn.world, 2).expect("pane 2");
    assert_eq!((p2.x, p2.y, p2.cols, p2.rows), (81, 25, 80, 24));

    // pane.new at explicit coordinates, focus:false keeps the previous focus.
    let r = setup.call(
        "pane.new",
        json!({"session": "t1", "x": 300, "y": 40, "cols": 50, "rows": 12, "focus": false}),
        Duration::from_secs(3),
    );
    let pn: PaneNewResult = serde_json::from_value(ok(&r).clone()).expect("pane.new xy");
    assert_eq!(pn.pane, 3);
    let p3 = pane(&pn.world, 3).expect("pane 3");
    assert_eq!((p3.x, p3.y, p3.cols, p3.rows), (300, 40, 50, 12));
    assert_eq!(pn.world.focus, Some(2), "focus:false must keep focus");

    // split with explicit cols/rows override: right of pane 2 (x=81+80+1=162)
    let r = setup.call(
        "split",
        json!({"session": "t1", "near": 2, "dir": "right", "cols": 30, "rows": 8}),
        Duration::from_secs(3),
    );
    let pn: PaneNewResult = serde_json::from_value(ok(&r).clone()).expect("split override");
    assert_eq!(pn.pane, 4);
    let p4 = pane(&pn.world, 4).expect("pane 4");
    assert_eq!((p4.x, p4.y, p4.cols, p4.rows), (162, 25, 30, 8));

    // pane.move changes only the position.
    let r = setup.call(
        "pane.move",
        json!({"session": "t1", "pane": 1, "x": 500, "y": 60}),
        Duration::from_secs(2),
    );
    let w = world_of(&r);
    let p1 = pane(&w, 1).expect("pane 1");
    assert_eq!((p1.x, p1.y, p1.cols, p1.rows), (500, 60, 80, 24));
    assert_eq!(w.focus, Some(4));

    // pane.set_geometry: position + size, then a frame with the new grid.
    let r = setup.call(
        "pane.set_geometry",
        json!({"session": "t1", "pane": 1, "x": 500, "y": 60, "cols": 44, "rows": 11}),
        Duration::from_secs(2),
    );
    let w = world_of(&r);
    let p1 = pane(&w, 1).expect("pane 1");
    assert_eq!((p1.x, p1.y, p1.cols, p1.rows), (500, 60, 44, 11));
    assert!(
        a.wait_event(
            "frame",
            |d| {
                serde_json::from_value::<Frame>(d.clone())
                    .map(|f| f.pane == 1 && f.cols == 44 && f.rows == 11)
                    .unwrap_or(false)
            },
            Duration::from_secs(3),
        )
        .is_some(),
        "no frame with the resized geometry"
    );

    // The PTY learned the new size: `stty size` inside pane 1 reports 11 rows 44 cols.
    let r = setup.call(
        "input",
        json!({"session": "t1", "pane": 1, "data": b"stty size\r".to_vec()}),
        Duration::from_secs(2),
    );
    assert_eq!(r["ok"], Value::Bool(true), "input pane 1: {r}");
    let r = setup.call(
        "wait",
        json!({"session": "t1", "pane": 1, "contains": "11 44", "timeout_ms": 4000}),
        Duration::from_secs(6),
    );
    assert_eq!(
        r["data"]["matched"],
        Value::Bool(true),
        "stty size in pane 1 did not report '11 44': {r}"
    );

    // BEL → attention=true, bell event, layout event; pane.focus clears attention.
    let r = setup.call(
        "input",
        json!({"session": "t1", "pane": 1, "data": b"printf '\\a'\r".to_vec()}),
        Duration::from_secs(2),
    );
    assert_eq!(r["ok"], Value::Bool(true));
    let w = poll_world(&mut setup, Duration::from_secs(3), |w| {
        pane(w, 1).map(|p| p.attention).unwrap_or(false)
    })
    .expect("attention was not raised by BEL in pane 1");
    assert!(pane(&w, 1).unwrap().attention);
    assert!(
        a.wait_event(
            "bell",
            |d| d.get("pane").and_then(|p| p.as_u64()) == Some(1),
            Duration::from_secs(3),
        )
        .is_some(),
        "client A got no bell event for pane 1"
    );
    assert!(
        a.wait_event(
            "layout",
            |d| {
                serde_json::from_value::<World>(d.clone())
                    .map(|w| pane(&w, 1).map(|p| p.attention).unwrap_or(false))
                    .unwrap_or(false)
            },
            Duration::from_secs(3),
        )
        .is_some(),
        "no layout event carrying attention=true"
    );
    let r = setup.call(
        "pane.focus",
        json!({"session": "t1", "pane": 1}),
        Duration::from_secs(2),
    );
    let w = world_of(&r);
    assert_eq!(w.focus, Some(1));
    assert!(!pane(&w, 1).unwrap().attention, "focus must clear attention");

    // pane.close: pane disappears; closed-focus moves to the smallest alive id.
    let r = setup.call(
        "pane.close",
        json!({"session": "t1", "pane": 1}),
        Duration::from_secs(2),
    );
    let w = world_of(&r);
    let ids: Vec<u32> = w.panes.iter().map(|p| p.id).collect();
    assert_eq!(ids, vec![0, 2, 3, 4], "closed pane still listed");
    assert_eq!(w.focus, Some(0), "focus must fall back to the smallest alive id");
    assert!(
        b.wait_event(
            "layout",
            |d| {
                serde_json::from_value::<World>(d.clone())
                    .map(|w| w.panes.len() == 4 && w.panes.iter().all(|p| p.id != 1))
                    .unwrap_or(false)
            },
            Duration::from_secs(3),
        )
        .is_some(),
        "client B got no layout after pane.close"
    );
    let r = setup.call(
        "snapshot",
        json!({"session": "t1", "pane": 1}),
        Duration::from_secs(2),
    );
    assert_eq!(r["ok"], Value::Bool(false), "closed pane still addressable");
    assert!(r["error"].as_str().unwrap_or("").contains("no such pane"));

    // exit event + exit_code for a short-lived argv pane.
    let r = setup.call(
        "pane.new",
        json!({"session": "t1", "x": 700, "y": 0, "argv": ["/bin/sh", "-c", "exit 7"]}),
        Duration::from_secs(3),
    );
    let pn: PaneNewResult = serde_json::from_value(ok(&r).clone()).expect("pane.new argv");
    let eid = pn.pane;
    let ex = a
        .wait_event(
            "exit",
            |d| d.get("pane").and_then(|p| p.as_u64()) == Some(eid as u64),
            Duration::from_secs(4),
        )
        .expect("client A got no exit event");
    let ex: ExitInfo = serde_json::from_value(ex["data"].clone()).expect("ExitInfo");
    assert_eq!((ex.pane, ex.code), (eid, 7));
    let w = poll_world(&mut setup, Duration::from_secs(2), |w| {
        pane(w, eid)
            .map(|p| !p.alive && p.exit_code == Some(7))
            .unwrap_or(false)
    })
    .expect("pane not marked dead with exit_code 7");
    let pe = pane(&w, eid).unwrap();
    assert!(!pe.alive);
    assert_eq!(pe.exit_code, Some(7));
    assert!(pe.attention, "non-zero exit must raise attention");

    // stats event ~2 Hz: cpu/mem + per-pane entries for every pane.
    // Wait for a fresh sample matching the current world (earlier ones may be buffered).
    let mut want: Vec<u32> = w.panes.iter().map(|p| p.id).collect();
    want.sort();
    let want_ids = want.clone();
    let st = a
        .wait_event(
            "stats",
            move |d| {
                serde_json::from_value::<Stats>(d.clone())
                    .map(|s| {
                        let mut g: Vec<u32> = s.panes.iter().map(|p| p.pane).collect();
                        g.sort();
                        g == want_ids
                    })
                    .unwrap_or(false)
            },
            Duration::from_secs(4),
        )
        .expect("client A got no stats event covering every pane");
    let st: Stats = serde_json::from_value(st["data"].clone()).expect("Stats");
    assert_eq!(st.session, "t1");
    assert!(
        st.mem_total_mb > 0 && st.mem_used_mb <= st.mem_total_mb,
        "bad mem: {} / {}",
        st.mem_used_mb,
        st.mem_total_mb
    );
    assert!(st.cpu_pct >= 0.0);
    let mut got: Vec<u32> = st.panes.iter().map(|p| p.pane).collect();
    got.sort();
    assert_eq!(got, want, "stats must cover every pane of the session");

    // session.list: panes count + pane-0 fields.
    let listed = setup.call("session.list", json!({}), Duration::from_secs(2));
    let sessions: Vec<SessionInfo> =
        serde_json::from_value(listed["data"]["sessions"].clone()).expect("session.list");
    let t1 = sessions.iter().find(|s| s.name == "t1").expect("t1 listed");
    assert_eq!(t1.panes as usize, w.panes.len());
    assert_eq!((t1.cols, t1.rows), (80, 24));
    assert!(t1.alive);
}

#[test]
fn s1_world_persist_roundtrip() {
    let dir = std::env::temp_dir().join(format!("tadd-s1p-{}", std::process::id()));
    let mut d = Daemon::start(dir.clone(), &["--no-main"]);
    let mut c = Client::connect(&d.sock);
    let r = c.call(
        "session.new",
        json!({"name": "t1", "shell": "/bin/sh", "cwd": "/tmp", "cols": 80, "rows": 24}),
        Duration::from_secs(3),
    );
    assert_eq!(r["ok"], Value::Bool(true), "session.new: {r}");

    // Build a non-trivial world: split + explicit pane + resize + camera + bookmarks.
    let r = c.call(
        "split",
        json!({"session": "t1", "near": 0, "dir": "right"}),
        Duration::from_secs(3),
    );
    assert_eq!(r["ok"], Value::Bool(true), "split: {r}");
    let r = c.call(
        "pane.new",
        json!({"session": "t1", "x": 250, "y": 30, "cols": 60, "rows": 14}),
        Duration::from_secs(3),
    );
    assert_eq!(r["ok"], Value::Bool(true), "pane.new: {r}");
    let r = c.call(
        "pane.set_geometry",
        json!({"session": "t1", "pane": 2, "x": 250, "y": 30, "cols": 64, "rows": 16}),
        Duration::from_secs(3),
    );
    assert_eq!(r["ok"], Value::Bool(true), "set_geometry: {r}");
    let r = c.call(
        "camera.set",
        json!({"session": "t1", "x": 12.5, "y": 3.25, "zoom": 0.75}),
        Duration::from_secs(2),
    );
    assert_eq!(r["ok"], Value::Bool(true), "camera.set: {r}");
    let r = c.call(
        "bookmark.add",
        json!({"session": "t1", "name": "work", "x": 81.0, "y": 0.0, "zoom": 1.25}),
        Duration::from_secs(2),
    );
    assert_eq!(r["ok"], Value::Bool(true), "bookmark.add: {r}");
    // One name = one bookmark: adding again overwrites.
    let r = c.call(
        "bookmark.add",
        json!({"session": "t1", "name": "work", "x": 99.0, "y": 2.0, "zoom": 2.0}),
        Duration::from_secs(2),
    );
    let w = world_of(&r);
    assert_eq!(w.bookmarks.len(), 1, "bookmark name must be unique");
    assert_eq!((w.bookmarks[0].x, w.bookmarks[0].y, w.bookmarks[0].zoom), (99.0, 2.0, 2.0));
    let r = c.call(
        "bookmark.add",
        json!({"session": "t1", "name": "origin", "x": 0.0, "y": 0.0, "zoom": 1.0}),
        Duration::from_secs(2),
    );
    assert_eq!(r["ok"], Value::Bool(true));
    let r = c.call(
        "bookmark.remove",
        json!({"session": "t1", "name": "origin"}),
        Duration::from_secs(2),
    );
    let w = world_of(&r);
    assert_eq!(w.bookmarks.len(), 1);
    assert_eq!(w.bookmarks[0].name, "work");
    // Name longer than 32 chars is rejected; unknown bookmark too.
    let long = "x".repeat(33);
    let r = c.call(
        "bookmark.add",
        json!({"session": "t1", "name": long, "x": 0.0, "y": 0.0, "zoom": 1.0}),
        Duration::from_secs(2),
    );
    assert_eq!(r["ok"], Value::Bool(false), "overlong bookmark accepted");
    let r = c.call(
        "bookmark.remove",
        json!({"session": "t1", "name": "missing"}),
        Duration::from_secs(2),
    );
    assert_eq!(r["ok"], Value::Bool(false), "removing unknown bookmark must fail");
    let r = c.call(
        "pane.focus",
        json!({"session": "t1", "pane": 2}),
        Duration::from_secs(2),
    );
    let before = world_of(&r);
    assert_eq!(before.panes.len(), 3);
    assert_eq!(before.focus, Some(2));
    assert_eq!(
        (before.camera.x, before.camera.y, before.camera.zoom),
        (12.5, 3.25, 0.75)
    );

    // State file is written on every layout change: valid JSON, version 1.
    let state_raw = std::fs::read_to_string(&d.state).expect("state file after layout change");
    let state_json: Value = serde_json::from_str(&state_raw).expect("state json");
    assert_eq!(state_json["version"], 1);
    assert_eq!(state_json["sessions"]["t1"]["panes"].as_array().unwrap().len(), 3);
    assert_eq!(state_json["sessions"]["t1"]["camera"]["zoom"], 0.75);
    assert_eq!(state_json["sessions"]["t1"]["focus"], 2);
    assert_eq!(state_json["sessions"]["t1"]["panes"][0]["shell"], "/bin/sh");
    assert_eq!(state_json["sessions"]["t1"]["panes"][0]["cwd"], "/tmp");

    // SIGTERM: daemon persists the world and removes its socket.
    d.stop();
    assert!(!d.sock.exists(), "socket left behind after SIGTERM");
    let state_raw2 = std::fs::read_to_string(&d.state).expect("state file after SIGTERM");
    let state_json2: Value = serde_json::from_str(&state_raw2).expect("state json after SIGTERM");
    assert_eq!(state_json2["sessions"]["t1"]["focus"], 2);
    assert_eq!(state_json2["sessions"]["t1"]["bookmarks"].as_array().unwrap().len(), 1);

    // Restart with the same --state and --socket. --shell/--cols/--rows are ignored.
    d.restart(&[
        "--shell",
        "/bin/definitely-not-a-shell",
        "--cols",
        "33",
        "--rows",
        "11",
    ]);
    let mut c2 = Client::connect(&d.sock);
    let after = world_of(&c2.call("world.get", json!({"session": "t1"}), Duration::from_secs(2)));
    assert_eq!(after.panes.len(), before.panes.len());
    for bp in &before.panes {
        let ap = pane(&after, bp.id)
            .unwrap_or_else(|| panic!("pane {} missing after restore", bp.id));
        assert_eq!(
            (ap.x, ap.y, ap.cols, ap.rows),
            (bp.x, bp.y, bp.cols, bp.rows),
            "pane {} geometry changed after restore",
            bp.id
        );
        assert_eq!(ap.shell, bp.shell, "pane {} shell changed", bp.id);
        assert_eq!(ap.cwd, bp.cwd, "pane {} cwd changed", bp.id);
        assert_eq!(ap.argv, bp.argv, "pane {} argv changed", bp.id);
        assert!(ap.alive, "pane {} was not restarted alive", bp.id);
    }
    assert_eq!(
        (after.camera.x, after.camera.y, after.camera.zoom),
        (before.camera.x, before.camera.y, before.camera.zoom),
        "camera changed after restore"
    );
    assert_eq!(after.focus, before.focus, "focus changed after restore");
    assert_eq!(after.bookmarks, before.bookmarks, "bookmarks changed after restore");
    // Restored sessions are not re-created from --cols/--rows.
    assert_eq!((pane(&after, 0).unwrap().cols, pane(&after, 0).unwrap().rows), (80, 24));
    let listed = c2.call("session.list", json!({}), Duration::from_secs(2));
    let sessions: Vec<SessionInfo> =
        serde_json::from_value(listed["data"]["sessions"].clone()).expect("session.list");
    assert_eq!(sessions.len(), 1, "restore must not add an extra main session");
    assert_eq!(sessions[0].name, "t1");
    assert_eq!(sessions[0].panes, 3);

    // Restored panes are live shells (fresh processes, old geometry).
    let r = c2.call(
        "input",
        json!({"session": "t1", "pane": 0, "data": b"echo RESTORED-$((40+2))\r".to_vec()}),
        Duration::from_secs(2),
    );
    assert_eq!(r["ok"], Value::Bool(true));
    let r = c2.call(
        "wait",
        json!({"session": "t1", "pane": 0, "contains": "RESTORED-42", "timeout_ms": 4000}),
        Duration::from_secs(6),
    );
    assert_eq!(r["data"]["matched"], Value::Bool(true), "restored pane 0 is not a live shell: {r}");
    let r = c2.call(
        "input",
        json!({"session": "t1", "pane": 2, "data": b"stty size\r".to_vec()}),
        Duration::from_secs(2),
    );
    assert_eq!(r["ok"], Value::Bool(true));
    let r = c2.call(
        "wait",
        json!({"session": "t1", "pane": 2, "contains": "16 64", "timeout_ms": 4000}),
        Duration::from_secs(6),
    );
    assert_eq!(r["data"]["matched"], Value::Bool(true), "restored pane 2 lost its size: {r}");

    // --no-restore starts fresh instead of restoring the state file.
    d.stop();
    let mut d2 = Daemon::start_existing(dir.clone(), &["--no-restore"]);
    let mut c3 = Client::connect(&d2.sock);
    let r = c3.call("world.get", json!({"session": "t1"}), Duration::from_secs(2));
    assert_eq!(r["ok"], Value::Bool(false), "--no-restore restored t1 anyway: {r}");
    let w = world_of(&c3.call("world.get", json!({"session": "main"}), Duration::from_secs(2)));
    assert_eq!(w.panes.len(), 1);
    assert_eq!((w.panes[0].x, w.panes[0].y), (0, 0));
    assert_eq!((w.panes[0].cols, w.panes[0].rows), (80, 24));
    d2.stop();
}
