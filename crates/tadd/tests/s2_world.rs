//! Integration tests for S2 (docs/S2.md, part A):
//! broadcast fanout/validation, search over scrollback+screen, recipes,
//! undo close, and cold restart with restored scrollback.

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

fn new_session(c: &mut Client, name: &str, cols: u16, rows: u16) {
    let r = c.call(
        "session.new",
        json!({"name": name, "shell": "/bin/sh", "cols": cols, "rows": rows}),
        Duration::from_secs(3),
    );
    assert_eq!(r["ok"], Value::Bool(true), "session.new {name}: {r}");
}

fn send_line(c: &mut Client, session: &str, pane: u32, line: &str) {
    let mut data = line.as_bytes().to_vec();
    data.push(b'\r');
    let r = c.call(
        "input",
        json!({"session": session, "pane": pane, "data": data}),
        Duration::from_secs(2),
    );
    assert_eq!(r["ok"], Value::Bool(true), "input pane {pane}: {r}");
}

fn wait_contains(c: &mut Client, session: &str, pane: u32, needle: &str, timeout_ms: u64) -> bool {
    let r = c.call(
        "wait",
        json!({"session": session, "pane": pane, "contains": needle, "timeout_ms": timeout_ms}),
        Duration::from_millis(timeout_ms + 2000),
    );
    assert_eq!(r["ok"], Value::Bool(true), "wait: {r}");
    r["data"]["matched"] == Value::Bool(true)
}

fn assert_contains(c: &mut Client, session: &str, pane: u32, needle: &str) {
    assert!(
        wait_contains(c, session, pane, needle, 6000),
        "pane {pane} never contained {needle:?}"
    );
}

fn snapshot_text(c: &mut Client, session: &str, pane: u32, scrollback: bool) -> String {
    let r = c.call(
        "snapshot",
        json!({"session": session, "pane": pane, "scrollback": scrollback}),
        Duration::from_secs(2),
    );
    let snap: Snapshot = serde_json::from_value(ok(&r).clone()).expect("Snapshot");
    if scrollback {
        snap.scrollback_text
    } else {
        snap.frame.text()
    }
}

fn tmp_dir(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!("tadd-s2-{tag}-{}", std::process::id()))
}

// ---------------------------------------------------------------- 1. broadcast

#[test]
fn s2_broadcast_fanout_and_validation() {
    let dir = tmp_dir("bcast");
    let d = Daemon::start(dir, &["--no-main"]);
    let mut c = Client::connect(&d.sock);
    new_session(&mut c, "t1", 80, 24);

    for (near, dirs, expect_id) in [(0u32, "right", 1u32), (0, "down", 2)] {
        let r = c.call(
            "pane.new",
            json!({"session": "t1", "near": near, "dir": dirs, "shell": "/bin/sh"}),
            Duration::from_secs(3),
        );
        let pn: PaneNewResult = serde_json::from_value(ok(&r).clone()).expect("pane.new");
        assert_eq!(pn.pane, expect_id);
    }
    assert_eq!(
        pane(&world_of(&c.call("world.get", json!({"session": "t1"}), Duration::from_secs(2))), 2)
            .map(|p| (p.x, p.y)),
        Some((0, 25))
    );

    // Unknown pane id is rejected and leaves the broadcast set unchanged.
    let bad = c.call(
        "broadcast.set",
        json!({"session": "t1", "panes": [1, 99]}),
        Duration::from_secs(2),
    );
    assert_eq!(bad["ok"], Value::Bool(false), "{bad}");
    let w = world_of(&c.call("world.get", json!({"session": "t1"}), Duration::from_secs(2)));
    assert!(w.broadcast.is_empty(), "rejected broadcast.set must not apply");

    // Attach a client so layout events are observed.
    let mut a = Client::connect(&d.sock);
    let ra = a.call("attach", json!({"session": "t1"}), Duration::from_secs(3));
    assert_eq!(ra["ok"], Value::Bool(true));

    // Duplicate ids are de-duplicated.
    let r = c.call(
        "broadcast.set",
        json!({"session": "t1", "panes": [1, 1, 2, 2]}),
        Duration::from_secs(2),
    );
    let w = world_of(&r);
    assert_eq!(w.broadcast, vec![1, 2]);

    // world.get and attach carry the broadcast set.
    let w = world_of(&c.call("world.get", json!({"session": "t1"}), Duration::from_secs(2)));
    assert_eq!(w.broadcast, vec![1, 2]);
    let ra = a.call("attach", json!({"session": "t1"}), Duration::from_secs(3));
    let att: AttachResult = serde_json::from_value(ok(&ra).clone()).expect("attach");
    assert_eq!(att.world.expect("world").broadcast, vec![1, 2]);

    // layout event carries broadcast.
    let lay = a
        .wait_event(
            "layout",
            |d| {
                serde_json::from_value::<World>(d.clone())
                    .map(|w| w.broadcast == vec![1, 2])
                    .unwrap_or(false)
            },
            Duration::from_secs(2),
        )
        .expect("no layout event with broadcast [1,2]");
    let lw: World = serde_json::from_value(lay["data"].clone()).unwrap();
    assert_eq!(lw.broadcast, vec![1, 2]);

    // Input addressed to pane 1 fans out to pane 2 (and pane 1), not pane 0.
    send_line(&mut c, "t1", 1, "echo BR-$((6+36))");
    assert_contains(&mut c, "t1", 1, "BR-42");
    assert_contains(&mut c, "t1", 2, "BR-42");
    assert!(
        !snapshot_text(&mut c, "t1", 0, false).contains("BR-42"),
        "pane 0 (not in broadcast) received broadcast input"
    );

    // Non-broadcast input stays local.
    send_line(&mut c, "t1", 0, "echo SOLO-$((1+1))");
    assert_contains(&mut c, "t1", 0, "SOLO-2");
    assert!(!wait_contains(&mut c, "t1", 1, "SOLO-2", 400));
    assert!(!wait_contains(&mut c, "t1", 2, "SOLO-2", 200));

    // Clearing disables the fanout.
    let r = c.call(
        "broadcast.set",
        json!({"session": "t1", "panes": []}),
        Duration::from_secs(2),
    );
    let w = world_of(&r);
    assert!(w.broadcast.is_empty());
    send_line(&mut c, "t1", 1, "echo ONLY1-$((1+1))");
    assert_contains(&mut c, "t1", 1, "ONLY1-2");
    assert!(
        !wait_contains(&mut c, "t1", 2, "ONLY1-2", 400),
        "pane 2 got input after broadcast clear"
    );
    // input addressed to a non-broadcast pane never reaches broadcast members.
    send_line(&mut c, "t1", 2, "echo ONLY2-$((1+2))");
    assert_contains(&mut c, "t1", 2, "ONLY2-3");
    assert!(!wait_contains(&mut c, "t1", 1, "ONLY2-3", 400));
}

// ---------------------------------------------------------------- 2. search

#[test]
fn s2_search_scrollback_screen_panes_limit_total() {
    let dir = tmp_dir("search");
    let d = Daemon::start(dir, &["--no-main"]);
    let mut c = Client::connect(&d.sock);
    new_session(&mut c, "t1", 80, 24);
    let r = c.call(
        "pane.new",
        json!({"session": "t1", "near": 0, "dir": "right", "shell": "/bin/sh"}),
        Duration::from_secs(3),
    );
    assert_eq!(r["ok"], Value::Bool(true));

    // Pane 0: many lines so early ones land in scrollback; plus a visible marker.
    send_line(
        &mut c,
        "t1",
        0,
        "for i in $(seq 1 60); do echo SB-$i; done; echo VISIBLE-MARK-9",
    );
    assert_contains(&mut c, "t1", 0, "SB-60");
    assert_contains(&mut c, "t1", 0, "VISIBLE-MARK-9");
    // Pane 1: marker on screen and a shared token for cross-pane ordering.
    send_line(&mut c, "t1", 1, "echo CROSS-77; echo SB-ORDER; echo 'Привет-MiXeD'");
    assert_contains(&mut c, "t1", 1, "Привет-MiXeD");
    send_line(&mut c, "t1", 0, "echo SB-ORDER");

    // Case-insensitive match in scrollback.
    let r = c.call(
        "search",
        json!({"session": "t1", "query": "sb-37"}),
        Duration::from_secs(2),
    );
    let res: SearchResult = serde_json::from_value(ok(&r).clone()).expect("SearchResult");
    assert!(res.total >= 1, "SB-37 not found: {res:?}");
    let m = res
        .matches
        .iter()
        .find(|m| m.pane == 0 && m.text.contains("SB-37"))
        .unwrap_or_else(|| panic!("no pane 0 SB-37 match: {res:?}"));
    assert!(m.scrollback, "SB-37 should be in scrollback: {m:?}");
    assert!(m.line < 60, "unexpected line index {}", m.line);

    // Screen match: scrollback=false.
    let r = c.call(
        "search",
        json!({"session": "t1", "query": "visible-mark-9"}),
        Duration::from_secs(2),
    );
    let res: SearchResult = serde_json::from_value(ok(&r).clone()).unwrap();
    let vis: Vec<_> = res
        .matches
        .iter()
        .filter(|m| m.pane == 0 && m.text.trim() == "VISIBLE-MARK-9")
        .collect();
    assert_eq!(vis.len(), 1, "expected one output line for marker: {res:?}");
    assert!(
        !vis[0].scrollback,
        "visible screen line marked scrollback: {:?}",
        vis[0]
    );

    // Unicode lowercase matching.
    let r = c.call(
        "search",
        json!({"session": "t1", "query": "привет-mixed"}),
        Duration::from_secs(2),
    );
    let res: SearchResult = serde_json::from_value(ok(&r).clone()).unwrap();
    assert!(res.total >= 1, "unicode lowercase search failed: {res:?}");
    let m = res
        .matches
        .iter()
        .find(|m| m.pane == 1 && m.text.trim() == "Привет-MiXeD")
        .unwrap_or_else(|| panic!("unicode output line not found: {res:?}"));
    assert!(!m.scrollback);

    // Pane filter.
    let r = c.call(
        "search",
        json!({"session": "t1", "pane": 1, "query": "CROSS-77"}),
        Duration::from_secs(2),
    );
    let res: SearchResult = serde_json::from_value(ok(&r).clone()).unwrap();
    assert!(res.total >= 1, "pane filter found nothing: {res:?}");
    assert!(res.matches.iter().all(|m| m.pane == 1));
    assert!(res.matches.iter().any(|m| m.text.trim() == "CROSS-77"));
    assert!(!res.matches.iter().find(|m| m.text.trim() == "CROSS-77").unwrap().scrollback);
    let r = c.call(
        "search",
        json!({"session": "t1", "pane": 0, "query": "CROSS-77"}),
        Duration::from_secs(2),
    );
    let res: SearchResult = serde_json::from_value(ok(&r).clone()).unwrap();
    assert_eq!(res.total, 0);
    assert!(res.matches.is_empty());

    // Ordering: panes by id, lines ascending; total may exceed limit.
    let r = c.call(
        "search",
        json!({"session": "t1", "query": "sb-", "limit": 5}),
        Duration::from_secs(2),
    );
    let res: SearchResult = serde_json::from_value(ok(&r).clone()).unwrap();
    assert_eq!(res.matches.len(), 5);
    assert!(res.total > 5, "total must count beyond limit: {res:?}");
    assert!(
        res.matches.windows(2).all(|w| {
            (w[0].pane, w[0].line) <= (w[1].pane, w[1].line)
        }),
        "matches not ordered by (pane, line): {res:?}"
    );
    // Cross-pane ordering: SB-ORDER appears in pane 0 then pane 1.
    let r = c.call(
        "search",
        json!({"session": "t1", "query": "SB-ORDER"}),
        Duration::from_secs(2),
    );
    let res: SearchResult = serde_json::from_value(ok(&r).clone()).unwrap();
    let exact: Vec<&SearchMatch> = res
        .matches
        .iter()
        .filter(|m| m.text.trim() == "SB-ORDER")
        .collect();
    assert_eq!(exact.len(), 2, "expected SB-ORDER in both panes: {res:?}");
    assert_eq!(exact[0].pane, 0);
    assert_eq!(exact[1].pane, 1);

    // limit=0 clamps to 1; huge limit continues to work.
    let r = c.call(
        "search",
        json!({"session": "t1", "query": "sb-", "limit": 0}),
        Duration::from_secs(2),
    );
    let res: SearchResult = serde_json::from_value(ok(&r).clone()).unwrap();
    assert_eq!(res.matches.len(), 1);
    let r = c.call(
        "search",
        json!({"session": "t1", "query": "ZZ-NOPE"}),
        Duration::from_secs(2),
    );
    let res: SearchResult = serde_json::from_value(ok(&r).clone()).unwrap();
    assert_eq!(res.total, 0);
    assert!(res.matches.is_empty());

    // Errors: empty query, unknown pane, unknown session.
    for params in [
        json!({"session": "t1", "query": ""}),
        json!({"session": "t1", "query": "x", "pane": 99}),
        json!({"session": "nope", "query": "x"}),
    ] {
        let r = c.call("search", params, Duration::from_secs(2));
        assert_eq!(r["ok"], Value::Bool(false), "expected error: {r}");
    }
}

// ---------------------------------------------------------------- 3. recipe

#[test]
fn s2_recipe_apply() {
    let dir = tmp_dir("recipe");
    let d = Daemon::start(dir, &["--no-main"]);
    let mut c = Client::connect(&d.sock);

    // recipe.apply without session: creates "main"; auto placement; commands typed.
    let recipe = Recipe {
        name: Some("r1".into()),
        camera: Some(Camera { x: 1.5, y: -2.0, zoom: 0.5 }),
        panes: vec![
            RecipePane {
                shell: Some("/bin/sh".into()),
                command: Some("echo R0-$((40+2))".into()),
                ..Default::default()
            },
            RecipePane {
                shell: Some("/bin/sh".into()),
                command: Some("echo R1-$((40+3))".into()),
                ..Default::default()
            },
        ],
    };
    let r = c.call(
        "recipe.apply",
        serde_json::to_value(RecipeApplyParams {
            session: None,
            recipe: recipe.clone(),
        })
        .unwrap(),
        Duration::from_secs(5),
    );
    let w = world_of(&r);
    assert_eq!(w.session, "main");
    assert_eq!(w.panes.len(), 2);
    assert_eq!(w.focus, Some(0));
    assert!(w.broadcast.is_empty());
    assert_eq!((w.camera.x, w.camera.y, w.camera.zoom), (1.5, -2.0, 0.5));
    // Defaults: 80x24; second pane auto-placed right of the first (x = 0+80+1).
    let p0 = pane(&w, 0).unwrap();
    assert_eq!((p0.x, p0.y, p0.cols, p0.rows), (0, 0, 80, 24));
    let p1 = pane(&w, 1).unwrap();
    assert_eq!((p1.x, p1.y, p1.cols, p1.rows), (81, 0, 80, 24));
    assert!(p0.alive && p1.alive);
    assert_contains(&mut c, "main", 0, "R0-42");
    assert_contains(&mut c, "main", 1, "R1-43");

    // Rebuild existing session: explicit geometry, camera/bookmarks preserved
    // when recipe has no camera, broadcast cleared, old panes replaced.
    let r = c.call(
        "bookmark.add",
        json!({"session": "main", "name": "keep", "x": 1.0, "y": 2.0, "zoom": 1.0}),
        Duration::from_secs(2),
    );
    assert_eq!(r["ok"], Value::Bool(true));
    let r = c.call(
        "camera.set",
        json!({"session": "main", "x": 9.0, "y": 8.0, "zoom": 1.0}),
        Duration::from_secs(2),
    );
    assert_eq!(r["ok"], Value::Bool(true));
    let r = c.call(
        "broadcast.set",
        json!({"session": "main", "panes": [0, 1]}),
        Duration::from_secs(2),
    );
    assert_eq!(r["ok"], Value::Bool(true));

    let mut a = Client::connect(&d.sock);
    let ra = a.call("attach", json!({"session": "main"}), Duration::from_secs(3));
    assert_eq!(ra["ok"], Value::Bool(true));

    let recipe2 = Recipe {
        name: Some("r2".into()),
        camera: None,
        panes: vec![
            RecipePane {
                x: Some(10),
                y: Some(5),
                cols: Some(40),
                rows: Some(10),
                shell: Some("/bin/sh".into()),
                command: Some("echo RE0-$((1+1))".into()),
                ..Default::default()
            },
            RecipePane {
                x: Some(51),
                y: Some(5),
                cols: Some(30),
                rows: Some(8),
                shell: Some("/bin/sh".into()),
                command: Some("echo RE1-$((1+2))".into()),
                ..Default::default()
            },
        ],
    };
    let r = c.call(
        "recipe.apply",
        serde_json::to_value(RecipeApplyParams {
            session: Some("main".into()),
            recipe: recipe2,
        })
        .unwrap(),
        Duration::from_secs(5),
    );
    let w = world_of(&r);
    assert_eq!(w.panes.len(), 2);
    assert_eq!(w.focus, Some(0));
    assert!(w.broadcast.is_empty(), "recipe.apply must clear broadcast");
    assert_eq!(w.bookmarks.len(), 1, "bookmarks must survive recipe.apply");
    assert_eq!(w.bookmarks[0].name, "keep");
    assert_eq!(
        (w.camera.x, w.camera.y, w.camera.zoom),
        (9.0, 8.0, 1.0),
        "camera must stay when recipe has no camera"
    );
    let p0 = pane(&w, 0).unwrap();
    assert_eq!((p0.x, p0.y, p0.cols, p0.rows), (10, 5, 40, 10));
    let p1 = pane(&w, 1).unwrap();
    assert_eq!((p1.x, p1.y, p1.cols, p1.rows), (51, 5, 30, 8));
    let lay = a
        .wait_event(
            "layout",
            |d| {
                serde_json::from_value::<World>(d.clone())
                    .map(|w| {
                        w.panes.len() == 2
                            && w.panes[0].cols == 40
                            && w.panes[1].x == 51
                            && w.broadcast.is_empty()
                    })
                    .unwrap_or(false)
            },
            Duration::from_secs(3),
        )
        .expect("no layout event for rebuilt world");
    assert_eq!(world_from_evt(&lay).panes[1].rows, 8);
    assert_contains(&mut c, "main", 0, "RE0-2");
    assert_contains(&mut c, "main", 1, "RE1-3");

    // Empty panes -> error.
    let empty = Recipe {
        name: None,
        camera: None,
        panes: Vec::new(),
    };
    let r = c.call(
        "recipe.apply",
        serde_json::to_value(RecipeApplyParams {
            session: Some("main".into()),
            recipe: empty,
        })
        .unwrap(),
        Duration::from_secs(2),
    );
    assert_eq!(r["ok"], Value::Bool(false), "empty recipe must fail: {r}");

    // Explicit session name that does not exist yet; one pane with shell/cwd.
    let recipe3 = Recipe {
        name: None,
        camera: None,
        panes: vec![RecipePane {
            x: Some(5),
            y: Some(6),
            cols: Some(20),
            rows: Some(7),
            shell: Some("/bin/sh".into()),
            cwd: Some("/tmp".into()),
            argv: None,
            command: Some("pwd".into()),
        }],
    };
    let r = c.call(
        "recipe.apply",
        serde_json::to_value(RecipeApplyParams {
            session: Some("other".into()),
            recipe: recipe3,
        })
        .unwrap(),
        Duration::from_secs(5),
    );
    let w = world_of(&r);
    assert_eq!(w.session, "other");
    assert_eq!(w.panes.len(), 1);
    assert_eq!(
        (w.panes[0].x, w.panes[0].y, w.panes[0].cols, w.panes[0].rows),
        (5, 6, 20, 7)
    );
    assert_eq!(w.panes[0].cwd.as_deref(), Some("/tmp"));
    assert_contains(&mut c, "other", 0, "/tmp");
}

fn world_from_evt(v: &Value) -> World {
    serde_json::from_value(v["data"].clone()).expect("World event")
}

// ---------------------------------------------------------------- 4. undelete

#[test]
fn s2_undelete() {
    let dir = tmp_dir("undelete");
    let d = Daemon::start(dir, &["--no-main"]);
    let mut c = Client::connect(&d.sock);
    new_session(&mut c, "t1", 80, 24);
    let r = c.call(
        "pane.new",
        json!({"session": "t1", "near": 0, "dir": "right", "shell": "/bin/sh"}),
        Duration::from_secs(3),
    );
    assert_eq!(r["ok"], Value::Bool(true));

    // Pane 0: custom geometry, marker + enough lines to scroll into scrollback.
    let r = c.call(
        "pane.set_geometry",
        json!({"session": "t1", "pane": 0, "x": 7, "y": 8, "cols": 50, "rows": 12}),
        Duration::from_secs(2),
    );
    assert_eq!(r["ok"], Value::Bool(true));
    send_line(
        &mut c,
        "t1",
        0,
        "echo UNDEL-MARK-99; for i in $(seq 1 40); do echo UD-$i; done",
    );
    assert_contains(&mut c, "t1", 0, "UD-40");

    let mut a = Client::connect(&d.sock);
    let ra = a.call("attach", json!({"session": "t1"}), Duration::from_secs(3));
    assert_eq!(ra["ok"], Value::Bool(true));

    // No closed panes yet -> undelete fails.
    let r = c.call(
        "pane.undelete",
        json!({"session": "t1"}),
        Duration::from_secs(2),
    );
    assert_eq!(r["ok"], Value::Bool(false), "undelete with nothing closed: {r}");

    // Close pane 0.
    let r = c.call(
        "pane.close",
        json!({"session": "t1", "pane": 0}),
        Duration::from_secs(2),
    );
    let w = world_of(&r);
    assert!(pane(&w, 0).is_none());
    // Drain events accumulated before the close; then undelete must emit layout+frame.
    a.events.clear();
    let _ = a.wait_event(
        "layout",
        |d| {
            serde_json::from_value::<World>(d.clone())
                .map(|w| w.panes.iter().all(|p| p.id != 0))
                .unwrap_or(false)
        },
        Duration::from_secs(1),
    );
    a.events.clear();

    let r = c.call(
        "pane.undelete",
        json!({"session": "t1"}),
        Duration::from_secs(3),
    );
    let pn: PaneNewResult = serde_json::from_value(ok(&r).clone()).expect("PaneNewResult");
    assert_eq!(pn.pane, 0, "undelete must reuse the old pane id");
    let p0 = pane(&pn.world, 0).expect("restored pane in world");
    assert_eq!((p0.x, p0.y, p0.cols, p0.rows), (7, 8, 50, 12));
    assert!(p0.alive);
    assert_eq!(p0.exit_code, None);
    assert!(!p0.attention);
    assert_eq!(pn.world.focus, Some(0), "focus must move to the restored pane");
    let _ = a
        .wait_event(
            "layout",
            |d| {
                serde_json::from_value::<World>(d.clone())
                    .map(|w| w.focus == Some(0) && w.panes.iter().any(|p| p.id == 0))
                    .unwrap_or(false)
            },
            Duration::from_secs(2),
        )
        .expect("no layout event after undelete");
    let _ = a
        .wait_event(
            "frame",
            |d| {
                serde_json::from_value::<Frame>(d.clone())
                    .map(|f| f.pane == 0 && f.cols == 50 && f.rows == 12)
                    .unwrap_or(false)
            },
            Duration::from_secs(2),
        )
        .expect("no initial frame after undelete");

    // Restored screen/scrollback still has the marker.
    let sb = snapshot_text(&mut c, "t1", 0, true);
    assert!(sb.contains("UNDEL-MARK-99"), "marker lost on undelete: {sb}");
    assert!(sb.contains("UD-40"), "scrollback lost on undelete");
    // Restored pane is a fresh live process.
    send_line(&mut c, "t1", 0, "echo NEW-$((1+2))");
    assert_contains(&mut c, "t1", 0, "NEW-3");

    // Undelete a specific pane id (pane 1); it is gone from the undo list afterwards.
    let r = c.call(
        "pane.close",
        json!({"session": "t1", "pane": 1}),
        Duration::from_secs(2),
    );
    assert_eq!(r["ok"], Value::Bool(true));
    let r = c.call(
        "pane.undelete",
        json!({"session": "t1", "pane": 1}),
        Duration::from_secs(3),
    );
    let pn: PaneNewResult = serde_json::from_value(ok(&r).clone()).expect("undelete by id");
    assert_eq!(pn.pane, 1);
    let p1 = pane(&pn.world, 1).unwrap();
    assert_eq!((p1.x, p1.y, p1.cols, p1.rows), (81, 0, 80, 24));
    let r = c.call(
        "pane.undelete",
        json!({"session": "t1", "pane": 1}),
        Duration::from_secs(2),
    );
    assert_eq!(r["ok"], Value::Bool(false), "second undelete of same id: {r}");

    // Id already in use after a recipe rebuild -> ok:false.
    let r = c.call(
        "pane.close",
        json!({"session": "t1", "pane": 1}),
        Duration::from_secs(2),
    );
    assert_eq!(r["ok"], Value::Bool(true));
    let recipe = Recipe {
        name: None,
        camera: None,
        panes: vec![
            RecipePane { shell: Some("/bin/sh".into()), ..Default::default() },
            RecipePane { shell: Some("/bin/sh".into()), ..Default::default() },
        ],
    };
    let r = c.call(
        "recipe.apply",
        serde_json::to_value(RecipeApplyParams {
            session: Some("t1".into()),
            recipe,
        })
        .unwrap(),
        Duration::from_secs(5),
    );
    assert_eq!(r["ok"], Value::Bool(true), "rebuild: {r}");
    let r = c.call(
        "pane.undelete",
        json!({"session": "t1", "pane": 1}),
        Duration::from_secs(2),
    );
    assert_eq!(r["ok"], Value::Bool(false), "id in use must fail: {r}");
    assert!(
        r["error"].as_str().unwrap_or("").contains("in use"),
        "{r}"
    );
}

// ---------------------------------------------------------------- 5. cold restart

#[test]
fn s2_cold_restart_restores_scrollback() {
    let dir = tmp_dir("cold");
    let mut d = Daemon::start(dir.clone(), &["--no-main"]);
    let mut c = Client::connect(&d.sock);
    new_session(&mut c, "t1", 80, 24);
    let r = c.call(
        "pane.new",
        json!({"session": "t1", "near": 0, "dir": "right", "shell": "/bin/sh"}),
        Duration::from_secs(3),
    );
    assert_eq!(r["ok"], Value::Bool(true));

    // Pane 0: marker + >2000 lines (check tail cap and scrollback restore).
    send_line(
        &mut c,
        "t1",
        0,
        "for i in $(seq 1 2100); do echo CS-$i; done; echo COLD-MARK-$((6*7)); for i in $(seq 1 30); do echo TAIL-$i; done",
    );
    assert_contains(&mut c, "t1", 0, "TAIL-30");
    // Pane 1: will be closed, to test undo persistence across restart.
    send_line(&mut c, "t1", 1, "echo UNDO-PERSIST-55");
    assert_contains(&mut c, "t1", 1, "UNDO-PERSIST-55");
    let r = c.call(
        "pane.close",
        json!({"session": "t1", "pane": 1}),
        Duration::from_secs(2),
    );
    assert_eq!(r["ok"], Value::Bool(true));
    // Let the reader threads digest the output before SIGTERM.
    std::thread::sleep(Duration::from_millis(150));

    // Shutdown persists state + screens sidecar (forced, not throttled).
    d.stop();
    let sidecar = dir.join("world.json.screens.json");
    assert!(sidecar.exists(), "screens sidecar missing: {}", sidecar.display());
    let side_raw = std::fs::read_to_string(&sidecar).expect("read sidecar");
    let side: Value = serde_json::from_str(&side_raw).expect("sidecar json");
    assert_eq!(side["version"], 1);
    let pane0_snap = &side["screens"]["t1"]["0"];
    let lines = pane0_snap["lines"].as_array().expect("lines array");
    assert!(lines.len() <= 2000, "sidecar lines not capped: {}", lines.len());
    assert_eq!(lines.len(), 2000, "expected a 2000-line tail");
    let sb_lines = pane0_snap["scrollback_lines"].as_u64().unwrap() as usize;
    assert!(sb_lines > 0 && sb_lines <= lines.len());
    let joined: Vec<&str> = lines.iter().map(|v| v.as_str().unwrap_or("")).collect();
    assert!(
        joined.iter().any(|l| l.contains("COLD-MARK-42")),
        "marker not in screens sidecar"
    );
    assert!(
        joined.iter().any(|l| l.contains("CS-2100")),
        "recent scrollback missing from sidecar"
    );
    assert!(
        joined.iter().rev().take(40).any(|l| l.contains("TAIL-30"))
            && joined.iter().rev().take(60).any(|l| l.contains("CS-2100")),
        "recent scrollback missing from sidecar tail"
    );
    // Undo snapshot persisted in state file.
    let state_raw = std::fs::read_to_string(&d.state).expect("state");
    let state_json: Value = serde_json::from_str(&state_raw).expect("state json");
    let undo = state_json["sessions"]["t1"]["undo"].as_array().expect("undo");
    assert_eq!(undo.len(), 1);
    assert_eq!(undo[0]["id"], 1);
    let undo_lines = undo[0]["lines"].as_array().expect("undo lines");
    assert!(undo_lines
        .iter()
        .any(|v| v.as_str().unwrap_or("").contains("UNDO-PERSIST-55")));

    // Restart with the same state: scrollback restored before the new prompt.
    d.restart(&["--shell", "/bin/sh"]);
    let mut c2 = Client::connect(&d.sock);
    let w = world_of(&c2.call("world.get", json!({"session": "t1"}), Duration::from_secs(2)));
    assert_eq!(w.panes.len(), 1, "closed pane 1 must stay closed");
    assert_eq!((w.panes[0].cols, w.panes[0].rows), (80, 24));
    let snap_r = c2.call(
        "snapshot",
        json!({"session": "t1", "pane": 0, "scrollback": true}),
        Duration::from_secs(2),
    );
    let snap: Snapshot = serde_json::from_value(ok(&snap_r).clone()).expect("snapshot");
    assert!(
        snap.frame.scrollback_len > 0,
        "restored pane has no scrollback"
    );
    assert!(
        snap.scrollback_text.contains("COLD-MARK-42"),
        "cold restart lost the marker"
    );
    assert!(snap.scrollback_text.contains("CS-2100"));
    assert!(snap.scrollback_text.contains("TAIL-30"));
    // Search finds the restored marker (case-insensitive) flagged as scrollback.
    let r = c2.call(
        "search",
        json!({"session": "t1", "query": "cold-mark-42"}),
        Duration::from_secs(2),
    );
    let res: SearchResult = serde_json::from_value(ok(&r).clone()).expect("search");
    assert!(res.total >= 1, "search after restart missed marker: {res:?}");
    let m = res
        .matches
        .iter()
        .find(|m| m.pane == 0 && m.text.contains("COLD-MARK-42"))
        .expect("marker match");
    assert!(m.scrollback);

    // Restored pane runs a fresh shell after the restored text.
    send_line(&mut c2, "t1", 0, "echo AFTER-RESTART-$((40+2))");
    assert_contains(&mut c2, "t1", 0, "AFTER-RESTART-42");

    // Undo list survived the restart: pane 1 comes back with its old screen.
    let r = c2.call(
        "pane.undelete",
        json!({"session": "t1", "pane": 1}),
        Duration::from_secs(3),
    );
    let pn: PaneNewResult = serde_json::from_value(ok(&r).clone()).expect("undelete after restart");
    assert_eq!(pn.pane, 1);
    let sb = snapshot_text(&mut c2, "t1", 1, true);
    assert!(sb.contains("UNDO-PERSIST-55"), "undo snapshot lost: {sb}");

    // --no-restore starts clean (state and sidecar ignored).
    d.stop();
    let mut d2 = Daemon::start_existing(dir.clone(), &["--no-restore"]);
    let mut c3 = Client::connect(&d2.sock);
    let r = c3.call("world.get", json!({"session": "t1"}), Duration::from_secs(2));
    assert_eq!(r["ok"], Value::Bool(false), "--no-restore restored t1");
    let w = world_of(&c3.call("world.get", json!({"session": "main"}), Duration::from_secs(2)));
    assert_eq!(w.panes.len(), 1);
    let text = snapshot_text(&mut c3, "main", 0, true);
    assert!(!text.contains("COLD-MARK-42"), "--no-restore kept old scrollback");
    d2.stop();
}
