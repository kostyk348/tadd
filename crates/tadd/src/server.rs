//! Daemon state, PTY reader threads, JSON-RPC dispatch and client connections.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tadd_proto::*;
use tadd_vt::Screen;

use crate::pty;

/// Frame coalescing interval per session (~60 Hz max).
pub const FRAME_INTERVAL: Duration = Duration::from_millis(16);

/// Message queued to a connection's single writer thread.
#[derive(Clone)]
pub enum Out {
    Resp(Resp),
    Evt(Evt),
}

pub struct Session {
    pub name: String,
    pub pid: i32,
    pub alive: bool,
    pub shell: String,
    pub screen: Screen,
    pub master: i32,
    pub seq: u64,
    pub last_change: Instant,
    pub last_sent: Instant,
    pub dirty: bool,
    pub subscribers: Vec<(u64, mpsc::Sender<Out>)>,
}

pub struct ServerState {
    pub sessions: HashMap<String, Session>,
    pub sock_path: String,
    pub shell: String,
}

pub type Shared = Arc<Mutex<ServerState>>;

pub static STOP: AtomicBool = AtomicBool::new(false);

pub fn lock_state(shared: &Shared) -> MutexGuard<'_, ServerState> {
    shared.lock().unwrap_or_else(|e| e.into_inner())
}

fn send_evt(s: &mut Session, evt: &Evt) {
    s.subscribers
        .retain(|(_, tx)| tx.send(Out::Evt(evt.clone())).is_ok());
}

/// Build the current frame, bump seq, broadcast to subscribers.
fn flush_frame(s: &mut Session) -> Frame {
    s.seq += 1;
    let frame = Frame::from_screen(&s.name, &s.screen, s.seq);
    let data = serde_json::to_value(&frame).unwrap_or(Value::Null);
    let evt = Evt::new("frame", data);
    send_evt(s, &evt);
    s.last_sent = Instant::now();
    s.dirty = false;
    frame
}

fn current_frame(s: &Session) -> Frame {
    Frame::from_screen(&s.name, &s.screen, s.seq)
}

fn resize_session(s: &mut Session, cols: u16, rows: u16) {
    let cols = cols.max(1);
    let rows = rows.max(1);
    s.screen.resize(cols as usize, rows as usize);
    if s.master >= 0 {
        let ws = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        unsafe {
            libc::ioctl(s.master, libc::TIOCSWINSZ, &ws as *const libc::winsize);
            if s.alive && s.pid > 0 {
                libc::kill(s.pid, libc::SIGWINCH);
            }
        }
    }
    s.last_change = Instant::now();
}

fn write_all_fd(fd: i32, mut data: &[u8]) -> std::io::Result<()> {
    while !data.is_empty() {
        let n = unsafe { libc::write(fd, data.as_ptr() as *const libc::c_void, data.len()) };
        if n < 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            return Err(err);
        }
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "short write to pty",
            ));
        }
        data = &data[n as usize..];
    }
    Ok(())
}

fn exit_code(status: i32) -> i32 {
    if libc::WIFEXITED(status) {
        libc::WEXITSTATUS(status)
    } else if libc::WIFSIGNALED(status) {
        128 + libc::WTERMSIG(status)
    } else {
        0
    }
}

/// Create and register a session, then start its PTY reader thread.
pub fn create_session(
    shared: &Shared,
    name: Option<String>,
    shell: Option<String>,
    cwd: Option<String>,
    cols: u16,
    rows: u16,
    argv: Option<Vec<String>>,
    env: Vec<(String, String)>,
) -> Result<String, String> {
    let (name, master, pid, shell_path) = {
        let mut st = lock_state(shared);
        let name = match name {
            Some(n) if !n.trim().is_empty() => n,
            _ => {
                let mut i = 1usize;
                loop {
                    let cand = format!("s{i}");
                    if !st.sessions.contains_key(&cand) {
                        break cand;
                    }
                    i += 1;
                }
            }
        };
        if st.sessions.contains_key(&name) {
            return Err(format!("session '{name}' already exists"));
        }
        let cols = cols.max(1);
        let rows = rows.max(1);
        let shell_path = match shell {
            Some(s) if !s.trim().is_empty() => s,
            _ => st.shell.clone(),
        };
        let prog_argv = match argv {
            Some(a) if !a.is_empty() => a,
            _ => vec![shell_path.clone()],
        };
        let opts = pty::SpawnOpts {
            argv: prog_argv,
            cwd,
            cols,
            rows,
            env_extra: env,
            sock_path: st.sock_path.clone(),
        };
        let (master, pid) = pty::spawn(&opts).map_err(|e| format!("spawn failed: {e}"))?;
        let sess = Session {
            name: name.clone(),
            pid,
            alive: true,
            shell: shell_path.clone(),
            screen: Screen::new(cols as usize, rows as usize),
            master,
            seq: 0,
            last_change: Instant::now(),
            last_sent: Instant::now() - FRAME_INTERVAL,
            dirty: false,
            subscribers: Vec::new(),
        };
        st.sessions.insert(name.clone(), sess);
        (name, master, pid, shell_path)
    };

    let shared2 = shared.clone();
    let name2 = name.clone();
    let _ = std::thread::Builder::new()
        .name(format!("pty-{name}"))
        .spawn(move || reader_loop(shared2, name2, master, pid));
    let _ = shell_path;
    Ok(name)
}

fn finish_session(shared: &Shared, name: &str, code: i32) {
    let mut st = lock_state(shared);
    if let Some(s) = st.sessions.get_mut(name) {
        if s.alive {
            if s.dirty {
                flush_frame(s);
            }
            s.alive = false;
            s.master = -1;
            let evt = Evt::new(
                "exit",
                serde_json::to_value(ExitInfo {
                    session: name.to_string(),
                    code,
                })
                .unwrap_or(Value::Null),
            );
            send_evt(s, &evt);
        }
    }
}

fn reap(pid: i32) -> Option<i32> {
    let mut status: libc::c_int = 0;
    let w = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
    if w == pid {
        Some(exit_code(status))
    } else {
        None
    }
}

fn reader_loop(shared: Shared, name: String, master: i32, pid: i32) {
    let mut buf = [0u8; 8192];

    let finish = |shared: &Shared, code: i32| {
        finish_session(shared, &name, code);
        unsafe {
            libc::close(master);
        }
    };

    loop {
        // 1. Child exited?
        if let Some(code) = reap(pid) {
            finish(&shared, code);
            return;
        }

        // 2. How long may we sleep in poll?
        let now = Instant::now();
        let timeout_ms: i32 = {
            let st = lock_state(&shared);
            match st.sessions.get(&name) {
                Some(s) if s.dirty => {
                    let elapsed = now.saturating_duration_since(s.last_sent);
                    if elapsed >= FRAME_INTERVAL {
                        0
                    } else {
                        let rem = FRAME_INTERVAL - elapsed;
                        (rem.as_millis() as i32).clamp(1, 16)
                    }
                }
                _ => 20,
            }
        };

        let mut pfd = libc::pollfd {
            fd: master,
            events: libc::POLLIN,
            revents: 0,
        };
        let pr = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };

        if pr > 0 {
            if pfd.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
                let n = unsafe {
                    libc::read(master, buf.as_mut_ptr() as *mut libc::c_void, buf.len())
                };
                if n > 0 {
                    let data = &buf[..n as usize];
                    let mut st = lock_state(&shared);
                    if let Some(s) = st.sessions.get_mut(&name) {
                        s.screen.feed(data);
                        s.last_change = Instant::now();
                        let resp = s.screen.take_responses();
                        if !resp.is_empty() && s.master >= 0 {
                            let _ = write_all_fd(s.master, &resp);
                        }
                        if s.screen.take_bell() {
                            let evt = Evt::new(
                                "bell",
                                serde_json::to_value(SessionRef {
                                    session: name.clone(),
                                })
                                .unwrap_or(Value::Null),
                            );
                            send_evt(s, &evt);
                        }
                        s.dirty = true;
                        if Instant::now().saturating_duration_since(s.last_sent)
                            >= FRAME_INTERVAL
                        {
                            flush_frame(s);
                        }
                    }
                } else if n < 0 {
                    let err = std::io::Error::last_os_error();
                    if err.raw_os_error() == Some(libc::EINTR) {
                        continue;
                    }
                    // HUP/EIO: child is going away; reap briefly then finish.
                    let code = reap_wait(pid);
                    finish(&shared, code);
                    return;
                } else {
                    // EOF
                    let code = reap_wait(pid);
                    finish(&shared, code);
                    return;
                }
            }
        } else if pr == 0 {
            let mut st = lock_state(&shared);
            if let Some(s) = st.sessions.get_mut(&name) {
                if s.dirty
                    && Instant::now().saturating_duration_since(s.last_sent) >= FRAME_INTERVAL
                {
                    flush_frame(s);
                }
            }
        } else {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() != Some(libc::EINTR) {
                let code = reap_wait(pid);
                finish(&shared, code);
                return;
            }
        }
    }
}

/// After the PTY closes the child is usually exiting; wait up to ~200ms.
fn reap_wait(pid: i32) -> i32 {
    for _ in 0..40 {
        if let Some(code) = reap(pid) {
            return code;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    0
}

// ---------------------------------------------------------------- connections

pub fn serve(shared: Shared, listener: UnixListener) {
    listener.set_nonblocking(true).ok();
    loop {
        if STOP.load(Ordering::SeqCst) {
            break;
        }
        match listener.accept() {
            Ok((stream, _)) => {
                let _ = stream.set_nonblocking(false);
                let shared2 = shared.clone();
                let _ = std::thread::Builder::new()
                    .name("tadd-conn".into())
                    .spawn(move || handle_conn(shared2, stream));
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => {
                if STOP.load(Ordering::SeqCst) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
    shutdown(&shared);
}

pub fn shutdown(shared: &Shared) {
    let st = lock_state(shared);
    for (_, s) in st.sessions.iter() {
        if s.alive && s.pid > 0 {
            unsafe {
                libc::kill(-s.pid, libc::SIGHUP);
                libc::kill(s.pid, libc::SIGHUP);
            }
        }
    }
    let sock = st.sock_path.clone();
    drop(st);
    let _ = std::fs::remove_file(sock);
}

static NEXT_CONN_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn handle_conn(shared: Shared, stream: UnixStream) {
    let conn_id = NEXT_CONN_ID.fetch_add(1, Ordering::SeqCst);
    let (tx, rx) = mpsc::channel::<Out>();

    let mut wstream = match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    };
    let writer = std::thread::Builder::new()
        .name("tadd-writer".into())
        .spawn(move || {
            while let Ok(out) = rx.recv() {
                let line = match out {
                    Out::Resp(r) => serde_json::to_string(&r),
                    Out::Evt(e) => serde_json::to_string(&e),
                };
                let mut line = match line {
                    Ok(l) => l,
                    Err(_) => continue,
                };
                line.push('\n');
                if wstream.write_all(line.as_bytes()).is_err() {
                    break;
                }
                let _ = wstream.flush();
            }
        })
        .ok();

    let stream2 = match stream.try_clone() {
        Ok(s) => s,
        Err(_) => {
            drop(tx);
            if let Some(w) = writer {
                let _ = w.join();
            }
            return;
        }
    };
    let mut reader = BufReader::new(stream2);
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => break,
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req_parsed = serde_json::from_str::<Value>(trimmed);
        let reply = match req_parsed {
            Ok(val) => match serde_json::from_value::<Req>(val.clone()) {
                Ok(req) => dispatch(&shared, conn_id, &tx, &req),
                Err(e) => {
                    let id = val.get("id").and_then(|v| v.as_u64()).unwrap_or(0);
                    Reply {
                        resp: Resp::err(id, format!("bad request: {e}")),
                        attach: None,
                    }
                }
            },
            Err(e) => {
                // Best-effort id extraction from broken JSON.
                Reply {
                    resp: Resp::err(0, format!("bad json: {e}")),
                    attach: None,
                }
            }
        };

        // Response first, then register attachment (if any): ordering guarantees
        // the attach response precedes frame events on this connection.
        if tx.send(Out::Resp(reply.resp)).is_err() {
            break;
        }
        if let Some((session, stx)) = reply.attach {
            let mut st = lock_state(&shared);
            if let Some(s) = st.sessions.get_mut(&session) {
                s.subscribers.retain(|(id, _)| *id != conn_id);
                s.subscribers.push((conn_id, stx));
            }
        }
    }

    // Unsubscribe from every session and let the writer drain.
    {
        let mut st = lock_state(&shared);
        for (_, s) in st.sessions.iter_mut() {
            s.subscribers.retain(|(id, _)| *id != conn_id);
        }
    }
    drop(tx);
    if let Some(w) = writer {
        let _ = w.join();
    }
}

// ---------------------------------------------------------------- dispatch

pub struct Reply {
    pub resp: Resp,
    pub attach: Option<(String, mpsc::Sender<Out>)>,
}

impl Reply {
    fn ok(id: u64, data: Value) -> Self {
        Reply {
            resp: Resp::ok(id, data),
            attach: None,
        }
    }
    fn err(id: u64, msg: impl Into<String>) -> Self {
        Reply {
            resp: Resp::err(id, msg),
            attach: None,
        }
    }
}

fn parse_params<T: serde::de::DeserializeOwned>(req: &Req) -> Result<T, String> {
    let v = if req.params.is_null() {
        Value::Object(serde_json::Map::new())
    } else {
        req.params.clone()
    };
    serde_json::from_value::<T>(v).map_err(|e| format!("bad params: {e}"))
}

fn parse_attach(req: &Req) -> Result<(String, u16, u16), String> {
    if let Ok(p) = serde_json::from_value::<AttachParams>(req.params.clone()) {
        return Ok((p.session, p.cols, p.rows));
    }
    #[derive(serde::Deserialize)]
    struct Tolerant {
        session: String,
        #[serde(default)]
        cols: u16,
        #[serde(default)]
        rows: u16,
    }
    let v = if req.params.is_null() {
        Value::Object(serde_json::Map::new())
    } else {
        req.params.clone()
    };
    let t: Tolerant = serde_json::from_value(v).map_err(|e| format!("bad params: {e}"))?;
    Ok((t.session, t.cols, t.rows))
}

fn dispatch(shared: &Shared, conn_id: u64, tx: &mpsc::Sender<Out>, req: &Req) -> Reply {
    match req.method.as_str() {
        "ping" => Reply::ok(req.id, json!({"pong": true, "version": PROTO_VERSION})),

        "session.list" => {
            let st = lock_state(shared);
            let mut sessions: Vec<SessionInfo> = st
                .sessions
                .values()
                .map(|s| SessionInfo {
                    name: s.name.clone(),
                    cols: s.screen.cols() as u16,
                    rows: s.screen.rows() as u16,
                    alive: s.alive,
                    pid: s.pid,
                    shell: s.shell.clone(),
                    title: s.screen.title().to_string(),
                })
                .collect();
            sessions.sort_by(|a, b| a.name.cmp(&b.name));
            Reply::ok(req.id, json!({"sessions": sessions}))
        }

        "session.new" => {
            let p: NewSessionParams = if req.params.is_null() {
                NewSessionParams::default()
            } else {
                match serde_json::from_value::<NewSessionParams>(req.params.clone()) {
                    Ok(p) => p,
                    Err(e) => return Reply::err(req.id, format!("bad params: {e}")),
                }
            };
            match create_session(
                shared,
                p.name,
                p.shell,
                p.cwd,
                p.cols.unwrap_or(80),
                p.rows.unwrap_or(24),
                p.argv,
                p.env,
            ) {
                Ok(name) => Reply::ok(req.id, json!(NewSessionResult { session: name })),
                Err(e) => Reply::err(req.id, e),
            }
        }

        "session.kill" => {
            let p: SessionRef = match parse_params(req) {
                Ok(p) => p,
                Err(e) => return Reply::err(req.id, e),
            };
            let removed = {
                let mut st = lock_state(shared);
                st.sessions.remove(&p.session)
            };
            match removed {
                Some(s) => {
                    if s.alive && s.pid > 0 {
                        unsafe {
                            libc::kill(-s.pid, libc::SIGHUP);
                            libc::kill(s.pid, libc::SIGHUP);
                        }
                    }
                    let evt = Evt::new(
                        "exit",
                        serde_json::to_value(ExitInfo {
                            session: p.session.clone(),
                            code: 129,
                        })
                        .unwrap_or(Value::Null),
                    );
                    let mut s = s;
                    send_evt(&mut s, &evt);
                    Reply::ok(req.id, json!({}))
                }
                None => Reply::err(req.id, format!("no such session: {}", p.session)),
            }
        }

        "attach" => {
            let (session, cols, rows) = match parse_attach(req) {
                Ok(v) => v,
                Err(e) => return Reply::err(req.id, e),
            };
            let mut st = lock_state(shared);
            let s = match st.sessions.get_mut(&session) {
                Some(s) => s,
                None => return Reply::err(req.id, format!("no such session: {session}")),
            };
            if cols > 0 && rows > 0 && (cols as usize != s.screen.cols() || rows as usize != s.screen.rows())
            {
                resize_session(s, cols, rows);
                flush_frame(s);
            }
            let frame = current_frame(s);
            let data = serde_json::to_value(AttachResult { frame }).unwrap_or(Value::Null);
            drop(st);
            Reply {
                resp: Resp::ok(req.id, data),
                attach: Some((session, tx.clone())),
            }
        }

        "detach" => {
            let p: SessionRef = match parse_params(req) {
                Ok(p) => p,
                Err(e) => return Reply::err(req.id, e),
            };
            let mut st = lock_state(shared);
            match st.sessions.get_mut(&p.session) {
                Some(s) => {
                    s.subscribers.retain(|(id, _)| *id != conn_id);
                    Reply::ok(req.id, json!({}))
                }
                None => Reply::err(req.id, format!("no such session: {}", p.session)),
            }
        }

        "input" => {
            let p: InputParams = match parse_params(req) {
                Ok(p) => p,
                Err(e) => return Reply::err(req.id, e),
            };
            if p.data.len() > 4 * 1024 * 1024 {
                return Reply::err(req.id, "input too large");
            }
            let st = lock_state(shared);
            let s = match st.sessions.get(&p.session) {
                Some(s) => s,
                None => return Reply::err(req.id, format!("no such session: {}", p.session)),
            };
            if !s.alive || s.master < 0 {
                return Reply::err(req.id, format!("session not alive: {}", p.session));
            }
            match write_all_fd(s.master, &p.data) {
                Ok(()) => Reply::ok(req.id, json!({})),
                Err(e) => Reply::err(req.id, format!("write failed: {e}")),
            }
        }

        "resize" => {
            let p: ResizeParams = match parse_params(req) {
                Ok(p) => p,
                Err(e) => return Reply::err(req.id, e),
            };
            let mut st = lock_state(shared);
            let s = match st.sessions.get_mut(&p.session) {
                Some(s) => s,
                None => return Reply::err(req.id, format!("no such session: {}", p.session)),
            };
            resize_session(s, p.cols, p.rows);
            let frame = flush_frame(s);
            Reply::ok(req.id, json!({"frame": frame}))
        }

        "snapshot" => {
            let p: SnapshotParams = match parse_params(req) {
                Ok(p) => p,
                Err(e) => return Reply::err(req.id, e),
            };
            let st = lock_state(shared);
            let s = match st.sessions.get(&p.session) {
                Some(s) => s,
                None => return Reply::err(req.id, format!("no such session: {}", p.session)),
            };
            let frame = current_frame(s);
            let snap = if p.scrollback {
                Snapshot {
                    frame,
                    scrollback: s
                        .screen
                        .scrollback()
                        .iter()
                        .map(|line| line_to_dto(line))
                        .collect(),
                    scrollback_text: s.screen.text_with_scrollback(),
                }
            } else {
                Snapshot {
                    frame,
                    scrollback: Vec::new(),
                    scrollback_text: String::new(),
                }
            };
            Reply::ok(req.id, serde_json::to_value(snap).unwrap_or(Value::Null))
        }

        "wait" => dispatch_wait(shared, req),

        "signal" => {
            let p: SignalParams = match parse_params(req) {
                Ok(p) => p,
                Err(e) => return Reply::err(req.id, e),
            };
            let sig = match p.signal.as_str() {
                "int" => libc::SIGINT,
                "term" => libc::SIGTERM,
                "kill" => libc::SIGKILL,
                "hup" => libc::SIGHUP,
                other => return Reply::err(req.id, format!("unknown signal: {other}")),
            };
            let st = lock_state(shared);
            let s = match st.sessions.get(&p.session) {
                Some(s) => s,
                None => return Reply::err(req.id, format!("no such session: {}", p.session)),
            };
            if !s.alive || s.pid <= 0 {
                return Reply::err(req.id, format!("session not alive: {}", p.session));
            }
            let rc = unsafe { libc::kill(s.pid, sig) };
            if rc != 0 {
                return Reply::err(req.id, format!("kill failed: {}", std::io::Error::last_os_error()));
            }
            Reply::ok(req.id, json!({}))
        }

        other => Reply::err(req.id, format!("unknown method: {other}")),
    }
}

fn dispatch_wait(shared: &Shared, req: &Req) -> Reply {
    let scrollback = req
        .params
        .get("scrollback")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let p: WaitParams = match parse_params(req) {
        Ok(p) => p,
        Err(e) => return Reply::err(req.id, e),
    };
    let start = Instant::now();
    let timeout = Duration::from_millis(p.timeout_ms);

    loop {
        let st = lock_state(shared);
        let s = match st.sessions.get(&p.session) {
            Some(s) => s,
            None => return Reply::err(req.id, format!("no such session: {}", p.session)),
        };
        let frame = current_frame(s);
        if let Some(ref needle) = p.contains {
            let text = if scrollback {
                s.screen.text_with_scrollback()
            } else {
                s.screen.text()
            };
            if text.contains(needle.as_str()) {
                return Reply::ok(
                    req.id,
                    serde_json::to_value(WaitResult {
                        matched: true,
                        reason: "contains".into(),
                        frame,
                    })
                    .unwrap_or(Value::Null),
                );
            }
        }
        if let Some(idle_ms) = p.idle_ms {
            if Instant::now().saturating_duration_since(s.last_change)
                >= Duration::from_millis(idle_ms)
            {
                return Reply::ok(
                    req.id,
                    serde_json::to_value(WaitResult {
                        matched: true,
                        reason: "idle".into(),
                        frame,
                    })
                    .unwrap_or(Value::Null),
                );
            }
        }
        drop(st);
        if start.elapsed() >= timeout {
            let st = lock_state(shared);
            let s = match st.sessions.get(&p.session) {
                Some(s) => s,
                None => return Reply::err(req.id, format!("no such session: {}", p.session)),
            };
            let frame = current_frame(s);
            return Reply::ok(
                req.id,
                serde_json::to_value(WaitResult {
                    matched: false,
                    reason: "timeout".into(),
                    frame,
                })
                .unwrap_or(Value::Null),
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
