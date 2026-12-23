//! Unix-socket client for the `tadd` daemon: attach, input, resize, detach,
//! and a background reader thread that turns `frame`/`exit`/`bell` events into
//! [`ClientMsg`]s.

use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Mutex;
use std::thread;

use serde_json::Value;
use tadd_proto::{
    AttachParams, AttachResult, ExitInfo, Frame, InputParams, Req, ResizeParams, Resp, SessionRef,
};

/// Messages delivered from the daemon reader thread to the UI thread.
#[derive(Debug, Clone)]
pub enum ClientMsg {
    Frame(Frame),
    Exit(ExitInfo),
    Bell(String),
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
/// these are consumed and ignored by the reader thread).
#[derive(Debug)]
pub struct ClientHandle {
    writer: Mutex<UnixStream>,
    next_id: AtomicU64,
    pub session: String,
}

impl ClientHandle {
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

    pub fn input(&self, data: &[u8]) -> io::Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        let params = serde_json::to_value(InputParams { session: self.session.clone(), data: data.to_vec() })
            .map_err(|e| invalid(format!("serialize: {e}")))?;
        self.send("input", params).map(|_| ())
    }

    pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        let params = serde_json::to_value(ResizeParams { session: self.session.clone(), cols, rows })
            .map_err(|e| invalid(format!("serialize: {e}")))?;
        self.send("resize", params).map(|_| ())
    }

    pub fn detach(&self) -> io::Result<()> {
        let params = serde_json::to_value(SessionRef { session: self.session.clone() })
            .map_err(|e| invalid(format!("serialize: {e}")))?;
        self.send("detach", params).map(|_| ())
    }
}

/// Read lines until the response with `id` arrives (skipping events and
/// responses with other ids, which can only be stray pushes during the sync
/// phase).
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

/// Synchronous request/response round-trip (used before attaching, e.g. by
/// tools that only need one call).
pub fn rpc(stream: &mut UnixStream, id: u64, method: &str, params: Value) -> io::Result<Resp> {
    let req = Req { id, method: method.to_string(), params };
    send_req(stream, &req)?;
    let mut reader = BufReader::new(stream.try_clone()?);
    read_until_resp(&mut reader, id)
}

/// Blocking connect + attach.
///
/// Returns the write handle, the event receiver (filled by the background
/// reader thread) and the initial frame from `AttachResult`.
pub fn connect_and_attach(
    socket: &Path,
    session: &str,
    cols: u16,
    rows: u16,
) -> io::Result<(ClientHandle, Receiver<ClientMsg>, Frame)> {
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
            session: session.to_string(),
        },
        rx,
        res.frame,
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
                        // Response to an async request (input/resize/detach): ignore.
                        continue;
                    };
                    let data = v.get("data").cloned().unwrap_or(Value::Null);
                    match ev {
                        "frame" => {
                            if let Ok(f) = serde_json::from_value::<Frame>(data) {
                                if tx.send(ClientMsg::Frame(f)).is_err() {
                                    break;
                                }
                            }
                        }
                        "exit" => {
                            if let Ok(x) = serde_json::from_value::<ExitInfo>(data) {
                                let _ = tx.send(ClientMsg::Exit(x));
                            }
                        }
                        "bell" => {
                            let s = data
                                .get("session")
                                .and_then(|s| s.as_str())
                                .map(|s| s.to_string())
                                .or_else(|| data.as_str().map(|s| s.to_string()))
                                .unwrap_or_default();
                            let _ = tx.send(ClientMsg::Bell(s));
                        }
                        _ => {}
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

/// Check whether a daemon is reachable and answers `ping` (used for nicer CLI
/// errors and tests).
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
    use tadd_proto::CellDto;

    fn tmp_sock(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tadterm-client-test-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("tad.sock")
    }

    fn frame_text(session: &str) -> Frame {
        Frame {
            session: session.into(),
            cols: 2,
            rows: 1,
            cursor: [0, 1],
            cursor_visible: true,
            title: "t".into(),
            alt: false,
            app_cursor_keys: false,
            bracketed_paste: false,
            seq: 7,
            scrollback_len: 0,
            cells: vec![
                CellDto { ch: "O".into(), fg: 1, bg: 0, a: 0 },
                CellDto { ch: "K".into(), fg: 2, bg: 0, a: 0 },
            ],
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
        // XDG_RUNTIME_DIR takes precedence when set.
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
    fn attach_events_input_resize_detach() {
        let sock = tmp_sock("attach");
        let listener = UnixListener::bind(&sock).unwrap();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut r = BufReader::new(stream.try_clone().unwrap());
            let mut w = stream;
            let mut line = String::new();
            let mut seen = Vec::new();
            loop {
                line.clear();
                if r.read_line(&mut line).unwrap() == 0 {
                    break;
                }
                let req: Req = serde_json::from_str(line.trim()).unwrap();
                seen.push(req.method.clone());
                match req.method.as_str() {
                    "attach" => {
                        let res = AttachResult { frame: frame_text("s") };
                        let resp = Resp::ok(req.id, serde_json::to_value(res).unwrap());
                        writeln!(w, "{}", serde_json::to_string(&resp).unwrap()).unwrap();
                        w.flush().unwrap();
                        // Push a bell and then a frame event.
                        let bell = tadd_proto::Evt::new("bell", serde_json::to_value(SessionRef { session: "s".into() }).unwrap());
                        writeln!(w, "{}", serde_json::to_string(&bell).unwrap()).unwrap();
                        let mut f = frame_text("s");
                        f.seq = 8;
                        let ev = tadd_proto::Evt::new("frame", serde_json::to_value(&f).unwrap());
                        writeln!(w, "{}", serde_json::to_string(&ev).unwrap()).unwrap();
                        let ex = tadd_proto::Evt::new("exit", serde_json::to_value(ExitInfo { session: "s".into(), code: 0 }).unwrap());
                        writeln!(w, "{}", serde_json::to_string(&ex).unwrap()).unwrap();
                        w.flush().unwrap();
                    }
                    "input" | "resize" | "detach" => {
                        let resp = Resp::ok(req.id, serde_json::json!({}));
                        writeln!(w, "{}", serde_json::to_string(&resp).unwrap()).unwrap();
                        w.flush().unwrap();
                        if req.method == "detach" {
                            break;
                        }
                    }
                    _ => {}
                }
            }
            seen
        });

        let (client, rx, frame) = connect_and_attach(&sock, "s", 2, 1).unwrap();
        assert_eq!(frame.text(), "OK");
        assert_eq!(frame.seq, 7);
        client.input("привет".as_bytes()).unwrap();
        client.resize(3, 2).unwrap();

        // Collect events: bell, frame(seq 8), exit.
        let mut msgs = Vec::new();
        for _ in 0..3 {
            msgs.push(rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap());
        }
        assert!(matches!(&msgs[0], ClientMsg::Bell(s) if s == "s"));
        assert!(matches!(&msgs[1], ClientMsg::Frame(f) if f.seq == 8));
        assert!(matches!(&msgs[2], ClientMsg::Exit(x) if x.code == 0));

        client.detach().unwrap();
        let seen = server.join().unwrap();
        assert_eq!(seen, vec!["attach", "input", "resize", "detach"]);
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
}
