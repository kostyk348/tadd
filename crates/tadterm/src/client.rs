//! Unix-socket client for the `tadd` daemon: attach, pane-addressed input and
//! canvas operations, plus a background reader thread that turns
//! `frame`/`layout`/`stats`/`exit`/`bell` events into [`ClientMsg`]s.

use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Mutex;
use std::thread;

use serde_json::Value;
use tadd_proto::{
    AttachParams, AttachResult, BlockDetail, BlockGetParams, BlocksParams, BlocksResult,
    BookmarkAddParams, BookmarkRemoveParams, BroadcastSetParams, CameraSetParams, ExitInfo, Frame,
    InputParams, PaneEvent, PaneGeometryParams, PaneMoveParams, PaneNewParams, PaneRef,
    PaneUndeleteParams, Req, ResizeParams, Resp, SearchParams, SearchResult, SessionRef, Snapshot,
    SnapshotParams, SplitParams, Stats, World,
};

/// Messages delivered from the daemon reader thread to the UI thread.
#[derive(Debug, Clone)]
pub enum ClientMsg {
    Frame(Frame),
    Layout(World),
    Stats(Stats),
    Exit(ExitInfo),
    Bell(PaneEvent),
    Disconnected(String),
}

/// Default socket path: `$TADD_SOCK`, else `$XDG_RUNTIME_DIR/tadd/tadd.sock`,
/// else `/tmp/tadd-<uid>/tadd.sock`.
pub fn default_socket_path() -> PathBuf {
    if let Ok(p) = std::env::var("TADD_SOCK") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    if let Ok(d) = std::env::var("XDG_RUNTIME_DIR") {
        if !d.is_empty() {
            return PathBuf::from(d).join("tadd/tadd.sock");
        }
    }
    let uid = unsafe { libc::getuid() };
    PathBuf::from(format!("/tmp/tadd-{}/tadd.sock", uid))
}

fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

fn send_req(w: &mut impl Write, req: &Req) -> io::Result<()> {
    let mut line = serde_json::to_string(req).map_err(|e| invalid(format!("serialize: {e}")))?;
    line.push('\n');
    w.write_all(line.as_bytes())?;
    w.flush()
}

/// Client handle for fire-and-forget requests after attach (responses to
/// these are consumed and ignored by the reader thread; errors are logged).
#[derive(Debug)]
pub struct ClientHandle {
    writer: Mutex<UnixStream>,
    next_id: AtomicU64,
    socket: PathBuf,
    pub session: String,
}

impl ClientHandle {
    /// One-shot RPC on its own UDS connection: send `Req{id:1}`, read lines
    /// until `Resp{id:1}` (events ignored), close. Used for S2 calls
    /// (`snapshot`, `search`, `broadcast.set`, `pane.undelete`).
    fn oneshot(&self, method: &str, params: Value) -> io::Result<Value> {
        let mut stream = UnixStream::connect(&self.socket)?;
        let req = Req { id: 1, method: method.to_string(), params };
        send_req(&mut stream, &req)?;
        let mut reader = BufReader::new(stream.try_clone()?);
        let resp = read_until_resp(&mut reader, 1)?;
        if resp.ok {
            Ok(resp.data.unwrap_or(Value::Null))
        } else {
            Err(io::Error::new(
                io::ErrorKind::Other,
                resp.error.unwrap_or_else(|| format!("{method} failed")),
            ))
        }
    }

    /// Request a snapshot (optionally including scrollback lines as cells).
    pub fn snapshot(&self, pane: u32, scrollback: bool) -> io::Result<Snapshot> {
        let params = SnapshotParams { session: self.session.clone(), pane, scrollback };
        let v = serde_json::to_value(params).map_err(|e| invalid(format!("serialize: {e}")))?;
        let data = self.oneshot("snapshot", v)?;
        serde_json::from_value(data).map_err(|e| invalid(format!("bad Snapshot: {e}")))
    }

    /// Case-insensitive search over all panes (or one pane) of the session.
    pub fn search(
        &self,
        query: &str,
        pane: Option<u32>,
        limit: Option<u32>,
    ) -> io::Result<SearchResult> {
        let params = SearchParams {
            session: self.session.clone(),
            pane,
            query: query.to_string(),
            limit,
        };
        let v = serde_json::to_value(params).map_err(|e| invalid(format!("serialize: {e}")))?;
        let data = self.oneshot("search", v)?;
        serde_json::from_value(data).map_err(|e| invalid(format!("bad SearchResult: {e}")))
    }

    /// Replace the session's broadcast (synchronize-panes) pane set.
    pub fn broadcast_set(&self, panes: &[u32]) -> io::Result<()> {
        let params = BroadcastSetParams { session: self.session.clone(), panes: panes.to_vec() };
        let v = serde_json::to_value(params).map_err(|e| invalid(format!("serialize: {e}")))?;
        self.oneshot("broadcast.set", v).map(|_| ())
    }

    /// Undo close: restore the last closed pane (or a specific closed pane id).
    pub fn undelete(&self, pane: Option<u32>) -> io::Result<()> {
        let params = PaneUndeleteParams { session: self.session.clone(), pane };
        let v = serde_json::to_value(params).map_err(|e| invalid(format!("serialize: {e}")))?;
        self.oneshot("pane.undelete", v).map(|_| ())
    }

    /// S3: recent command blocks of the session, newest first.
    pub fn blocks_list(&self, pane: Option<u32>, limit: Option<u32>) -> io::Result<BlocksResult> {
        let params = BlocksParams { session: Some(self.session.clone()), pane, limit };
        let v = serde_json::to_value(params).map_err(|e| invalid(format!("serialize: {e}")))?;
        let data = self.oneshot("blocks.list", v)?;
        serde_json::from_value(data).map_err(|e| invalid(format!("bad BlocksResult: {e}")))
    }

    /// S3: one command block with its captured output text.
    pub fn block_get(&self, id: &str) -> io::Result<BlockDetail> {
        let params = BlockGetParams { session: Some(self.session.clone()), id: id.to_string() };
        let v = serde_json::to_value(params).map_err(|e| invalid(format!("serialize: {e}")))?;
        let data = self.oneshot("block.get", v)?;
        serde_json::from_value(data).map_err(|e| invalid(format!("bad BlockDetail: {e}")))
    }

    fn send(&self, method: &str, params: Value) -> io::Result<u64> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let req = Req { id, method: method.to_string(), params };
        let mut w = self
            .writer
            .lock()
            .map_err(|_| io::Error::new(io::ErrorKind::Other, "client writer lock poisoned"))?;
        send_req(&mut *w, &req)?;
        Ok(id)
    }

    /// Raw input bytes to a specific pane.
    pub fn input(&self, pane: u32, data: &[u8]) -> io::Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        let params = InputParams { session: self.session.clone(), pane, data: data.to_vec() };
        let v = serde_json::to_value(params).map_err(|e| invalid(format!("serialize: {e}")))?;
        self.send("input", v).map(|_| ())
    }

    /// Resize a pane's PTY/screen (also updates pane geometry server-side).
    pub fn resize_pane(&self, pane: u32, cols: u16, rows: u16) -> io::Result<()> {
        let params = ResizeParams { session: self.session.clone(), pane, cols, rows };
        let v = serde_json::to_value(params).map_err(|e| invalid(format!("serialize: {e}")))?;
        self.send("resize", v).map(|_| ())
    }

    pub fn set_geometry(&self, pane: u32, x: i32, y: i32, cols: u16, rows: u16) -> io::Result<()> {
        let params = PaneGeometryParams { session: self.session.clone(), pane, x, y, cols, rows };
        let v = serde_json::to_value(params).map_err(|e| invalid(format!("serialize: {e}")))?;
        self.send("pane.set_geometry", v).map(|_| ())
    }

    pub fn move_pane(&self, pane: u32, x: i32, y: i32) -> io::Result<()> {
        let params = PaneMoveParams { session: self.session.clone(), pane, x, y };
        let v = serde_json::to_value(params).map_err(|e| invalid(format!("serialize: {e}")))?;
        self.send("pane.move", v).map(|_| ())
    }

    pub fn split(&self, near: u32, dir: &str) -> io::Result<()> {
        let params = SplitParams {
            session: self.session.clone(),
            near,
            dir: dir.to_string(),
            cols: None,
            rows: None,
            shell: None,
            cwd: None,
            argv: None,
        };
        let v = serde_json::to_value(params).map_err(|e| invalid(format!("serialize: {e}")))?;
        self.send("split", v).map(|_| ())
    }

    /// Create a pane (session is filled from the handle).
    pub fn pane_new(&self, mut params: PaneNewParams) -> io::Result<()> {
        params.session = self.session.clone();
        let v = serde_json::to_value(params).map_err(|e| invalid(format!("serialize: {e}")))?;
        self.send("pane.new", v).map(|_| ())
    }

    pub fn close_pane(&self, pane: u32) -> io::Result<()> {
        let params = PaneRef { session: self.session.clone(), pane };
        let v = serde_json::to_value(params).map_err(|e| invalid(format!("serialize: {e}")))?;
        self.send("pane.close", v).map(|_| ())
    }

    pub fn focus(&self, pane: u32) -> io::Result<()> {
        let params = PaneRef { session: self.session.clone(), pane };
        let v = serde_json::to_value(params).map_err(|e| invalid(format!("serialize: {e}")))?;
        self.send("pane.focus", v).map(|_| ())
    }

    pub fn camera_set(&self, x: f32, y: f32, zoom: f32) -> io::Result<()> {
        let params = CameraSetParams { session: self.session.clone(), x, y, zoom };
        let v = serde_json::to_value(params).map_err(|e| invalid(format!("serialize: {e}")))?;
        self.send("camera.set", v).map(|_| ())
    }

    pub fn bookmark_add(&self, name: &str, x: f32, y: f32, zoom: f32) -> io::Result<()> {
        let params = BookmarkAddParams { session: self.session.clone(), name: name.to_string(), x, y, zoom };
        let v = serde_json::to_value(params).map_err(|e| invalid(format!("serialize: {e}")))?;
        self.send("bookmark.add", v).map(|_| ())
    }

    pub fn bookmark_remove(&self, name: &str) -> io::Result<()> {
        let params = BookmarkRemoveParams { session: self.session.clone(), name: name.to_string() };
        let v = serde_json::to_value(params).map_err(|e| invalid(format!("serialize: {e}")))?;
        self.send("bookmark.remove", v).map(|_| ())
    }

    pub fn detach(&self) -> io::Result<()> {
        let params = SessionRef { session: self.session.clone() };
        let v = serde_json::to_value(params).map_err(|e| invalid(format!("serialize: {e}")))?;
        self.send("detach", v).map(|_| ())
    }
}

/// Read lines until the response with `id` arrives (skipping events and
/// responses with other ids).
fn read_until_resp<R: BufRead>(reader: &mut R, id: u64) -> io::Result<Resp> {
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "daemon closed the connection before replying",
            ));
        }
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        let v: Value = serde_json::from_str(t).map_err(|e| invalid(format!("bad json from daemon: {e}")))?;
        if v.get("event").is_some() || v.get("id").is_none() {
            continue;
        }
        let resp: Resp = serde_json::from_value(v).map_err(|e| invalid(format!("bad response: {e}")))?;
        if resp.id == id {
            return Ok(resp);
        }
    }
}

/// Synchronous request/response round-trip (used before attaching).
pub fn rpc(stream: &mut UnixStream, id: u64, method: &str, params: Value) -> io::Result<Resp> {
    let req = Req { id, method: method.to_string(), params };
    send_req(stream, &req)?;
    let mut reader = BufReader::new(stream.try_clone()?);
    read_until_resp(&mut reader, id)
}

/// Blocking connect + attach (S1): returns the write handle, the event
/// receiver (filled by the background reader thread) and the full
/// [`AttachResult`] (pane-0 frame + world).
pub fn connect_and_attach(
    socket: &Path,
    session: &str,
    cols: u16,
    rows: u16,
) -> io::Result<(ClientHandle, Receiver<ClientMsg>, AttachResult)> {
    let mut stream = UnixStream::connect(socket)?;
    let params = serde_json::to_value(AttachParams { session: session.to_string(), cols, rows })
        .map_err(|e| invalid(format!("serialize: {e}")))?;
    let req = Req { id: 1, method: "attach".to_string(), params };
    send_req(&mut stream, &req)?;

    let mut reader = BufReader::new(stream.try_clone()?);
    let resp = read_until_resp(&mut reader, 1)?;
    if !resp.ok {
        return Err(io::Error::new(
            io::ErrorKind::Other,
            resp.error.unwrap_or_else(|| "attach failed".to_string()),
        ));
    }
    let data = resp.data.ok_or_else(|| invalid("attach response has no data"))?;
    let res: AttachResult = serde_json::from_value(data).map_err(|e| invalid(format!("bad AttachResult: {e}")))?;

    let (tx, rx) = mpsc::channel();
    spawn_reader(reader, tx);

    Ok((
        ClientHandle {
            writer: Mutex::new(stream),
            next_id: AtomicU64::new(2),
            socket: socket.to_path_buf(),
            session: session.to_string(),
        },
        rx,
        res,
    ))
}

fn spawn_reader<R: BufRead + Send + 'static>(mut reader: R, tx: Sender<ClientMsg>) {
    thread::spawn(move || {
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => {
                    let _ = tx.send(ClientMsg::Disconnected("eof".into()));
                    break;
                }
                Ok(_) => {
                    let t = line.trim();
                    if t.is_empty() {
                        continue;
                    }
                    let v: Value = match serde_json::from_str(t) {
                        Ok(v) => v,
                        Err(e) => {
                            let _ = tx.send(ClientMsg::Disconnected(format!("bad json: {e}")));
                            break;
                        }
                    };
                    let Some(ev) = v.get("event").and_then(|e| e.as_str()) else {
                        // Response to a fire-and-forget request: log errors, never panic.
                        if let Some(id) = v.get("id") {
                            if let Ok(resp) = serde_json::from_value::<Resp>(v.clone()) {
                                if !resp.ok {
                                    eprintln!(
                                        "tadterm: daemon error (id {}): {}",
                                        id,
                                        resp.error.unwrap_or_else(|| "unknown error".into())
                                    );
                                }
                            }
                        }
                        continue;
                    };
                    let data = v.get("data").cloned().unwrap_or(Value::Null);
                    let msg = match ev {
                        "frame" => serde_json::from_value::<Frame>(data).ok().map(ClientMsg::Frame),
                        "layout" => serde_json::from_value::<World>(data).ok().map(ClientMsg::Layout),
                        "stats" => serde_json::from_value::<Stats>(data).ok().map(ClientMsg::Stats),
                        "exit" => serde_json::from_value::<ExitInfo>(data).ok().map(ClientMsg::Exit),
                        "bell" => serde_json::from_value::<PaneEvent>(data).ok().map(ClientMsg::Bell),
                        _ => None,
                    };
                    if let Some(m) = msg {
                        if tx.send(m).is_err() {
                            break;
                        }
                    }
                }
                Err(e) => {
                    let _ = tx.send(ClientMsg::Disconnected(e.to_string()));
                    break;
                }
            }
        }
    });
}

/// Check whether a daemon is reachable and answers `ping`.
pub fn ping(socket: &Path) -> io::Result<Value> {
    let mut stream = UnixStream::connect(socket)?;
    let resp = rpc(&mut stream, 1, "ping", Value::Null)?;
    if resp.ok {
        Ok(resp.data.unwrap_or(Value::Null))
    } else {
        Err(io::Error::new(io::ErrorKind::Other, resp.error.unwrap_or_default()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use tadd_proto::{Camera, CellDto, PaneInfo};

    fn tmp_sock(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tadterm-client-test-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("tad.sock")
    }

    fn frame_text(session: &str, pane: u32) -> Frame {
        Frame {
            pane,
            session: session.into(),
            cols: 2,
            rows: 1,
            cursor: [0, 1],
            cursor_visible: true,
            title: "t".into(),
            alt: false,
            app_cursor_keys: false,
            bracketed_paste: false,
            mouse_mode: 0,
            cursor_shape: 0,
            kitty_flags: 0,
            osc52: None,
            osc52_seq: 0,
            links: Vec::new(),
            seq: 7,
            scrollback_len: 0,
            cells: vec![
                CellDto { ch: "O".into(), fg: 1, bg: 0, a: 0 },
                CellDto { ch: "K".into(), fg: 2, bg: 0, a: 0 },
            ],
        }
    }

    fn world_s(session: &str) -> World {
        World {
            session: session.into(),
            panes: vec![PaneInfo {
                id: 0,
                x: 0,
                y: 0,
                cols: 2,
                rows: 1,
                title: "t".into(),
                shell: "/bin/sh".into(),
                cwd: None,
                argv: None,
                alive: true,
                exit_code: None,
                attention: false,
                cpu_pct: 0.0,
            }],
            camera: Camera::default(),
            focus: Some(0),
            bookmarks: vec![],
            broadcast: vec![],
        }
    }

    #[test]
    fn default_socket_path_respects_env() {
        let old = std::env::var("TADD_SOCK").ok();
        std::env::set_var("TADD_SOCK", "/tmp/custom-tadd.sock");
        assert_eq!(default_socket_path(), PathBuf::from("/tmp/custom-tadd.sock"));
        std::env::remove_var("TADD_SOCK");
        let p = default_socket_path();
        let ps = p.to_string_lossy();
        assert!(
            ps.ends_with("tadd/tadd.sock") || ps.starts_with("/tmp/tadd-"),
            "unexpected default path: {p:?}"
        );
        let old_xdg = std::env::var("XDG_RUNTIME_DIR").ok();
        std::env::set_var("XDG_RUNTIME_DIR", "/run/user/1234");
        assert_eq!(default_socket_path(), PathBuf::from("/run/user/1234/tadd/tadd.sock"));
        match old_xdg {
            Some(v) => std::env::set_var("XDG_RUNTIME_DIR", v),
            None => std::env::remove_var("XDG_RUNTIME_DIR"),
        }
        if let Some(v) = old {
            std::env::set_var("TADD_SOCK", v);
        }
    }

    #[test]
    fn attach_events_and_canvas_ops() {
        let sock = tmp_sock("attach");
        let listener = UnixListener::bind(&sock).unwrap();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut r = BufReader::new(stream.try_clone().unwrap());
            let mut w = stream;
            let mut line = String::new();
            let mut seen: Vec<(String, Value)> = Vec::new();
            loop {
                line.clear();
                if r.read_line(&mut line).unwrap() == 0 {
                    break;
                }
                let req: Req = serde_json::from_str(line.trim()).unwrap();
                let method = req.method.clone();
                seen.push((req.method.clone(), req.params.clone()));
                match method.as_str() {
                    "attach" => {
                        let res = AttachResult { frame: frame_text("s", 0), world: Some(world_s("s")) };
                        let resp = Resp::ok(req.id, serde_json::to_value(res).unwrap());
                        writeln!(w, "{}", serde_json::to_string(&resp).unwrap()).unwrap();
                        w.flush().unwrap();
                        // Push layout, stats, bell, frame and exit events.
                        let ev = tadd_proto::Evt::new("layout", serde_json::to_value(world_s("s")).unwrap());
                        writeln!(w, "{}", serde_json::to_string(&ev).unwrap()).unwrap();
                        let stats = Stats { session: "s".into(), panes: vec![], cpu_pct: 12.0, mem_used_mb: 100, mem_total_mb: 200 };
                        let ev = tadd_proto::Evt::new("stats", serde_json::to_value(stats).unwrap());
                        writeln!(w, "{}", serde_json::to_string(&ev).unwrap()).unwrap();
                        let bell = tadd_proto::Evt::new("bell", serde_json::to_value(PaneEvent { session: "s".into(), pane: 0 }).unwrap());
                        writeln!(w, "{}", serde_json::to_string(&bell).unwrap()).unwrap();
                        let mut f = frame_text("s", 0);
                        f.seq = 8;
                        let ev = tadd_proto::Evt::new("frame", serde_json::to_value(&f).unwrap());
                        writeln!(w, "{}", serde_json::to_string(&ev).unwrap()).unwrap();
                        let ex = tadd_proto::Evt::new("exit", serde_json::to_value(ExitInfo { session: "s".into(), pane: 0, code: 0 }).unwrap());
                        writeln!(w, "{}", serde_json::to_string(&ex).unwrap()).unwrap();
                        w.flush().unwrap();
                    }
                    "detach" => {
                        let resp = Resp::ok(req.id, serde_json::json!({}));
                        writeln!(w, "{}", serde_json::to_string(&resp).unwrap()).unwrap();
                        w.flush().unwrap();
                        break;
                    }
                    "input" => {
                        // Return an error response once: the reader must survive it.
                        let resp = Resp::err(req.id, "no such pane");
                        writeln!(w, "{}", serde_json::to_string(&resp).unwrap()).unwrap();
                        w.flush().unwrap();
                        let f = frame_text("s", 0);
                        let ev = tadd_proto::Evt::new("frame", serde_json::to_value(&f).unwrap());
                        writeln!(w, "{}", serde_json::to_string(&ev).unwrap()).unwrap();
                        w.flush().unwrap();
                    }
                    _ => {
                        let resp = Resp::ok(req.id, serde_json::json!({}));
                        writeln!(w, "{}", serde_json::to_string(&resp).unwrap()).unwrap();
                        w.flush().unwrap();
                    }
                }
            }
            seen
        });

        let (client, rx, attach) = connect_and_attach(&sock, "s", 2, 1).unwrap();
        assert_eq!(attach.frame.text(), "OK");
        assert_eq!(attach.frame.seq, 7);
        assert_eq!(attach.world.as_ref().unwrap().panes.len(), 1);

        // Events pushed right after attach: layout, stats, bell, frame, exit.
        let mut msgs = Vec::new();
        for _ in 0..5 {
            msgs.push(rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap());
        }
        assert!(matches!(&msgs[0], ClientMsg::Layout(w) if w.session == "s"));
        assert!(matches!(&msgs[1], ClientMsg::Stats(s) if (s.cpu_pct - 12.0).abs() < 0.01));
        assert!(matches!(&msgs[2], ClientMsg::Bell(e) if e.pane == 0));
        assert!(matches!(&msgs[3], ClientMsg::Frame(f) if f.seq == 8));
        assert!(matches!(&msgs[4], ClientMsg::Exit(x) if x.code == 0));

        client.input(1, "привет".as_bytes()).unwrap();
        // The error response for input must not kill the reader; a frame follows.
        match rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap() {
            ClientMsg::Frame(f) => assert_eq!(f.seq, 7),
            other => panic!("expected frame after error response, got {other:?}"),
        }
        client.resize_pane(1, 30, 10).unwrap();
        client.set_geometry(1, 2, 3, 40, 12).unwrap();
        client.move_pane(1, 5, 6).unwrap();
        client.split(1, "down").unwrap();
        client
            .pane_new(PaneNewParams {
                session: String::new(),
                x: Some(0),
                y: Some(0),
                cols: Some(80),
                rows: Some(24),
                ..Default::default()
            })
            .unwrap();
        client.close_pane(1).unwrap();
        client.focus(1).unwrap();
        client.camera_set(1.5, 2.5, 1.25).unwrap();
        client.bookmark_add("home", 0.0, 0.0, 1.0).unwrap();
        client.bookmark_remove("home").unwrap();
        client.detach().unwrap();
        let seen = server.join().unwrap();
        let methods: Vec<&str> = seen.iter().map(|(m, _)| m.as_str()).collect();
        assert_eq!(
            methods,
            vec![
                "attach",
                "input",
                "resize",
                "pane.set_geometry",
                "pane.move",
                "split",
                "pane.new",
                "pane.close",
                "pane.focus",
                "camera.set",
                "bookmark.add",
                "bookmark.remove",
                "detach"
            ]
        );
        let find = |m: &str| seen.iter().find(|(name, _)| name == m).map(|(_, p)| p.clone()).unwrap();
        assert_eq!(find("input")["pane"], 1);
        assert_eq!(find("pane.move")["x"], 5);
        assert_eq!(find("split")["dir"], "down");
        assert_eq!(find("split")["near"], 1);
        assert_eq!(find("pane.new")["session"], "s");
        assert_eq!(find("camera.set")["zoom"], 1.25);
        assert_eq!(find("bookmark.add")["name"], "home");
        let _ = std::fs::remove_dir_all(sock.parent().unwrap());
    }

    #[test]
    fn attach_error_is_reported() {
        let sock = tmp_sock("err");
        let listener = UnixListener::bind(&sock).unwrap();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut r = BufReader::new(stream.try_clone().unwrap());
            let mut w = stream;
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            let req: Req = serde_json::from_str(line.trim()).unwrap();
            let resp = Resp::err(req.id, "no such session");
            writeln!(w, "{}", serde_json::to_string(&resp).unwrap()).unwrap();
            w.flush().unwrap();
        });
        let err = connect_and_attach(&sock, "nope", 2, 1).unwrap_err();
        assert!(err.to_string().contains("no such session"));
        server.join().unwrap();
        let _ = std::fs::remove_dir_all(sock.parent().unwrap());
    }

    #[test]
    fn connect_to_missing_socket_fails() {
        let err = connect_and_attach(Path::new("/tmp/tadterm-no-such-socket-xyz.sock"), "s", 2, 1);
        assert!(err.is_err());
    }

    #[test]
    fn oneshot_snapshot_search_broadcast_undelete() {
        use tadd_proto::{SearchMatch, SearchResult, Snapshot};
        let sock = tmp_sock("oneshot");
        let listener = UnixListener::bind(&sock).unwrap();
        let seen: std::sync::Arc<Mutex<Vec<(String, Value)>>> = Default::default();
        let seen_s = seen.clone();
        let n_conns = 8;
        let server = thread::spawn(move || {
            for _ in 0..n_conns {
                let (stream, _) = listener.accept().unwrap();
                let mut r = BufReader::new(stream.try_clone().unwrap());
                let mut w = stream;
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                let req: Req = serde_json::from_str(line.trim()).unwrap();
                assert_eq!(req.id, 1, "one-shot uses id 1");
                // An event line before the response must be skipped.
                let ev = tadd_proto::Evt::new("frame", serde_json::json!({"pane": 0}));
                writeln!(w, "{}", serde_json::to_string(&ev).unwrap()).unwrap();
                let (resp, rec) = if req.method == "snapshot" && req.params["pane"] == 9 {
                    (Resp::err(1, "no such pane"), (req.method.clone(), req.params.clone()))
                } else {
                    let data = match req.method.as_str() {
                        "snapshot" => serde_json::to_value(Snapshot {
                            frame: frame_text("s", 1),
                            scrollback: vec![vec![CellDto { ch: "A".into(), fg: 0, bg: 0, a: 0 }]],
                            scrollback_text: "A\nOK".into(),
                        })
                        .unwrap(),
                        "search" => serde_json::to_value(SearchResult {
                            matches: vec![SearchMatch {
                                pane: 1,
                                line: 7,
                                text: "OK".into(),
                                scrollback: true,
                            }],
                            total: 3,
                        })
                        .unwrap(),
                        _ => serde_json::json!({}),
                    };
                    (Resp::ok(1, data), (req.method.clone(), req.params.clone()))
                };
                writeln!(w, "{}", serde_json::to_string(&resp).unwrap()).unwrap();
                w.flush().unwrap();
                seen_s.lock().unwrap().push(rec);
            }
        });
        // Writer stream is just a pair (never used by one-shot RPCs).
        let (writer, _peer) = UnixStream::pair().unwrap();
        let handle = ClientHandle {
            writer: Mutex::new(writer),
            next_id: AtomicU64::new(2),
            socket: sock.clone(),
            session: "s".into(),
        };

        // snapshot
        let snap = handle.snapshot(1, true).unwrap();
        assert_eq!(snap.frame.text(), "OK");
        assert_eq!(snap.scrollback.len(), 1);
        assert_eq!(snap.scrollback[0][0].ch, "A");
        assert_eq!(snap.scrollback_text, "A\nOK");
        // snapshot error is propagated
        let err = handle.snapshot(9, false).unwrap_err();
        assert!(err.to_string().contains("no such pane"), "{err}");
        // search with pane+limit, then defaults (None/None)
        let res = handle.search("ok", Some(2), Some(50)).unwrap();
        assert_eq!(res.total, 3);
        assert_eq!(res.matches.len(), 1);
        assert_eq!((res.matches[0].pane, res.matches[0].line), (1, 7));
        assert!(res.matches[0].scrollback);
        let res2 = handle.search("x", None, None).unwrap();
        assert_eq!(res2.total, 3);
        // broadcast set/clear
        handle.broadcast_set(&[1, 3]).unwrap();
        handle.broadcast_set(&[]).unwrap();
        // undelete default (last) and specific pane
        handle.undelete(None).unwrap();
        handle.undelete(Some(4)).unwrap();
        server.join().unwrap();

        let seen = seen.lock().unwrap();
        let methods: Vec<&str> = seen.iter().map(|(m, _)| m.as_str()).collect();
        assert_eq!(
            methods,
            vec![
                "snapshot",
                "snapshot",
                "search",
                "search",
                "broadcast.set",
                "broadcast.set",
                "pane.undelete",
                "pane.undelete"
            ]
        );
        let find = |i: usize| &seen[i].1;
        assert_eq!(find(0)["session"], "s");
        assert_eq!(find(0)["pane"], 1);
        assert_eq!(find(0)["scrollback"], true);
        assert_eq!(find(1)["scrollback"], false);
        assert_eq!(find(2)["query"], "ok");
        assert_eq!(find(2)["pane"], 2);
        assert_eq!(find(2)["limit"], 50);
        assert!(find(3)["pane"].is_null());
        assert!(find(3)["limit"].is_null());
        assert_eq!(find(4)["panes"], serde_json::json!([1, 3]));
        assert_eq!(find(5)["panes"], serde_json::json!([]));
        assert_eq!(find(6)["session"], "s");
        assert!(find(6)["pane"].is_null());
        assert_eq!(find(7)["pane"], 4);
        let _ = std::fs::remove_dir_all(sock.parent().unwrap());
    }

    #[test]
    fn oneshot_blocks_list_and_block_get() {
        use tadd_proto::{BlockDetail, BlockInfo, BlocksResult};
        let sock = tmp_sock("blocks");
        let listener = UnixListener::bind(&sock).unwrap();
        let seen: std::sync::Arc<Mutex<Vec<(String, Value)>>> = Default::default();
        let seen_s = seen.clone();
        let n_conns = 4;
        let server = thread::spawn(move || {
            for _ in 0..n_conns {
                let (stream, _) = listener.accept().unwrap();
                let mut r = BufReader::new(stream.try_clone().unwrap());
                let mut w = stream;
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                let req: Req = serde_json::from_str(line.trim()).unwrap();
                assert_eq!(req.id, 1, "one-shot uses id 1");
                let (resp, rec) = if req.method == "block.get" && req.params["id"] == "nope" {
                    (Resp::err(1, "no such block: nope"), (req.method.clone(), req.params.clone()))
                } else {
                    let info = BlockInfo {
                        id: "p0-b1".into(),
                        pane: 0,
                        cmd: "echo HELLO-S3".into(),
                        cwd: Some("/tmp".into()),
                        exit_code: Some(0),
                        started_ms: 1000,
                        ended_ms: Some(1012),
                        duration_ms: Some(12),
                        running: false,
                        output_lines: 1,
                    };
                    let data = match req.method.as_str() {
                        "blocks.list" => serde_json::to_value(BlocksResult {
                            blocks: vec![info.clone()],
                            total: 2,
                        })
                        .unwrap(),
                        "block.get" => serde_json::to_value(BlockDetail {
                            info,
                            output: "HELLO-S3\n".into(),
                        })
                        .unwrap(),
                        other => panic!("unexpected method {other}"),
                    };
                    (Resp::ok(1, data), (req.method.clone(), req.params.clone()))
                };
                writeln!(w, "{}", serde_json::to_string(&resp).unwrap()).unwrap();
                w.flush().unwrap();
                seen_s.lock().unwrap().push(rec);
            }
        });
        let (writer, _peer) = UnixStream::pair().unwrap();
        let handle = ClientHandle {
            writer: Mutex::new(writer),
            next_id: AtomicU64::new(2),
            socket: sock.clone(),
            session: "s".into(),
        };

        let res = handle.blocks_list(Some(1), Some(200)).unwrap();
        assert_eq!(res.total, 2);
        assert_eq!(res.blocks.len(), 1);
        assert_eq!(res.blocks[0].id, "p0-b1");
        assert_eq!(res.blocks[0].cmd, "echo HELLO-S3");
        assert_eq!(res.blocks[0].exit_code, Some(0));
        let res2 = handle.blocks_list(None, None).unwrap();
        assert_eq!(res2.total, 2);
        let d = handle.block_get("p0-b1").unwrap();
        assert_eq!(d.info.id, "p0-b1");
        assert_eq!(d.info.pane, 0);
        assert_eq!(d.info.duration_ms, Some(12));
        assert_eq!(d.output, "HELLO-S3\n");
        let err = handle.block_get("nope").unwrap_err();
        assert_eq!(err.to_string(), "no such block: nope");
        server.join().unwrap();

        let seen = seen.lock().unwrap();
        let methods: Vec<&str> = seen.iter().map(|(m, _)| m.as_str()).collect();
        assert_eq!(methods, vec!["blocks.list", "blocks.list", "block.get", "block.get"]);
        // session is always the handle's session; pane/limit pass through.
        assert_eq!(seen[0].1["session"], "s");
        assert_eq!(seen[0].1["pane"], 1);
        assert_eq!(seen[0].1["limit"], 200);
        assert_eq!(seen[1].1["session"], "s");
        assert!(seen[1].1["pane"].is_null());
        assert!(seen[1].1["limit"].is_null());
        assert_eq!(seen[2].1["session"], "s");
        assert_eq!(seen[2].1["id"], "p0-b1");
        assert_eq!(seen[3].1["id"], "nope");
        let _ = std::fs::remove_dir_all(sock.parent().unwrap());
    }
}
