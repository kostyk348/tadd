//! Daemon state, PTY reader threads, JSON-RPC dispatch and client connections.
//!
//! S1: a session is a *world* of panes on a cell canvas (see docs/S1.md):
//! `Session { panes: BTreeMap<u32, Pane>, camera, focus, bookmarks, subscribers }`.
//! Every pane owns its PTY, `Screen`, geometry and frame throttle.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tadd_proto::*;
use tadd_vt::Screen;

use crate::pty;

/// Frame coalescing interval per pane (~60 Hz max).
pub const FRAME_INTERVAL: Duration = Duration::from_millis(16);
/// Stats broadcast interval (~2 Hz).
const STATS_INTERVAL: Duration = Duration::from_millis(500);

/// Message queued to a connection's single writer thread.
#[derive(Clone)]
pub enum Out {
    Resp(Resp),
    Evt(Evt),
}

// ---------------------------------------------------------------- world model

pub struct Pane {
    pub id: u32,
    pub x: i32,
    pub y: i32,
    pub cols: u16,
    pub rows: u16,
    pub shell: String,
    pub cwd: Option<String>,
    pub argv: Option<Vec<String>>,
    pub pid: i32,
    /// PTY master fd; -1 once the pane process has finished.
    pub master: i32,
    pub alive: bool,
    pub exit_code: Option<i32>,
    pub attention: bool,
    pub cpu_pct: f32,
    pub screen: Screen,
    /// OSC title if set, otherwise the shell path.
    pub title: String,
    pub seq: u64,
    pub last_change: Instant,
    pub last_sent: Instant,
    pub dirty: bool,
}

pub struct Session {
    pub name: String,
    pub panes: BTreeMap<u32, Pane>,
    pub next_pane_id: u32,
    pub camera: Camera,
    pub focus: Option<u32>,
    pub bookmarks: Vec<Bookmark>,
    pub subscribers: Vec<(u64, mpsc::Sender<Out>)>,
}

impl Session {
    fn new(name: &str) -> Self {
        Session {
            name: name.to_string(),
            panes: BTreeMap::new(),
            next_pane_id: 0,
            camera: Camera::default(),
            focus: None,
            bookmarks: Vec::new(),
            subscribers: Vec::new(),
        }
    }

    /// Build the frame of one pane without bumping its seq.
    fn current_frame(&self, pane_id: u32) -> Option<Frame> {
        let p = self.panes.get(&pane_id)?;
        Some(Frame::from_screen_pane(&self.name, pane_id, &p.screen, p.seq))
    }

    /// Bump seq, build the frame, broadcast it to the session's subscribers.
    fn flush_frame(&mut self, pane_id: u32) -> Option<Frame> {
        let name = self.name.clone();
        let frame = {
            let p = self.panes.get_mut(&pane_id)?;
            p.seq += 1;
            p.last_sent = Instant::now();
            p.dirty = false;
            Frame::from_screen_pane(&name, pane_id, &p.screen, p.seq)
        };
        let evt = Evt::new("frame", serde_json::to_value(&frame).unwrap_or(Value::Null));
        send_evt(self, &evt);
        Some(frame)
    }
}

pub struct ServerState {
    pub sessions: HashMap<String, Session>,
    pub sock_path: String,
    pub shell: String,
    pub state_path: String,
    /// True while restoring from disk (or before initial setup): suppress writes.
    pub suspend_persist: bool,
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

/// Project the session's panes into the wire `World`.
pub fn world_of(s: &Session) -> World {
    World {
        session: s.name.clone(),
        panes: s
            .panes
            .values()
            .map(|p| PaneInfo {
                id: p.id,
                x: p.x,
                y: p.y,
                cols: p.cols,
                rows: p.rows,
                title: p.title.clone(),
                shell: p.shell.clone(),
                cwd: p.cwd.clone(),
                argv: p.argv.clone(),
                alive: p.alive,
                exit_code: p.exit_code,
                attention: p.attention,
                cpu_pct: p.cpu_pct,
            })
            .collect(),
        camera: s.camera,
        focus: s.focus,
        bookmarks: s.bookmarks.clone(),
    }
}

fn world_for(st: &ServerState, name: &str) -> Option<World> {
    st.sessions.get(name).map(world_of)
}

/// Resize one pane's screen + PTY (+SIGWINCH) and update its geometry.
fn resize_pane(pane: &mut Pane, cols: u16, rows: u16) {
    let cols = cols.max(1);
    let rows = rows.max(1);
    pane.cols = cols;
    pane.rows = rows;
    pane.screen.resize(cols as usize, rows as usize);
    if pane.master >= 0 {
        let ws = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        unsafe {
            libc::ioctl(pane.master, libc::TIOCSWINSZ, &ws as *const libc::winsize);
            if pane.alive && pane.pid > 0 {
                libc::kill(pane.pid, libc::SIGWINCH);
            }
        }
    }
    pane.last_change = Instant::now();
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

fn reap(pid: i32) -> Option<i32> {
    let mut status: libc::c_int = 0;
    let w = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
    if w == pid {
        Some(exit_code(status))
    } else {
        None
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

// ---------------------------------------------------------------- spawn

/// Spawn a pane's process on a fresh PTY and build its state.
fn spawn_pane(
    id: u32,
    x: i32,
    y: i32,
    cols: u16,
    rows: u16,
    shell: Option<String>,
    cwd: Option<String>,
    argv: Option<Vec<String>>,
    env: Vec<(String, String)>,
    default_shell: &str,
    sock_path: &str,
) -> Result<Pane, String> {
    let cols = cols.max(1);
    let rows = rows.max(1);
    let shell_path = match shell {
        Some(s) if !s.trim().is_empty() => s,
        _ => default_shell.to_string(),
    };
    let prog_argv = match &argv {
        Some(a) if !a.is_empty() => a.clone(),
        _ => vec![shell_path.clone()],
    };
    let opts = pty::SpawnOpts {
        argv: prog_argv,
        cwd: cwd.clone(),
        cols,
        rows,
        env_extra: env,
        sock_path: sock_path.to_string(),
    };
    let (master, pid) = pty::spawn(&opts).map_err(|e| format!("spawn failed: {e}"))?;
    Ok(Pane {
        id,
        x,
        y,
        cols,
        rows,
        shell: shell_path.clone(),
        cwd,
        argv,
        pid,
        master,
        alive: true,
        exit_code: None,
        attention: false,
        cpu_pct: 0.0,
        screen: Screen::new(cols as usize, rows as usize),
        title: shell_path,
        seq: 0,
        last_change: Instant::now(),
        last_sent: Instant::now() - FRAME_INTERVAL,
        dirty: false,
    })
}

fn start_reader(shared: &Shared, name: String, pane_id: u32, master: i32, pid: i32) {
    let shared2 = shared.clone();
    let _ = std::thread::Builder::new()
        .name(format!("pty-{name}-{pane_id}"))
        .spawn(move || reader_loop(shared2, name, pane_id, master, pid));
}

// ---------------------------------------------------------------- sessions

/// Create a session holding one pane (id 0) and start its reader thread.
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
    let (name, sock_path, default_shell) = {
        let st = lock_state(shared);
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
        (name, st.sock_path.clone(), st.shell.clone())
    };
    let pane = spawn_pane(
        0,
        0,
        0,
        cols,
        rows,
        shell,
        cwd,
        argv,
        env,
        &default_shell,
        &sock_path,
    )?;
    let (master, pid) = (pane.master, pane.pid);
    let mut sess = Session::new(&name);
    sess.next_pane_id = 1;
    sess.focus = Some(0);
    sess.panes.insert(0, pane);
    {
        let mut st = lock_state(shared);
        if st.sessions.contains_key(&name) {
            // Lost a race with another session.new.
            unsafe {
                libc::kill(-pid, libc::SIGHUP);
                libc::kill(pid, libc::SIGHUP);
                libc::close(master);
            }
            return Err(format!("session '{name}' already exists"));
        }
        st.sessions.insert(name.clone(), sess);
        persist_all(&st);
    }
    start_reader(shared, name.clone(), 0, master, pid);
    Ok(name)
}

fn finish_pane(shared: &Shared, name: &str, pane_id: u32, code: i32) {
    let mut st = lock_state(shared);
    let mut info: Option<ExitInfo> = None;
    let mut need_flush = false;
    if let Some(s) = st.sessions.get_mut(name) {
        {
            if let Some(p) = s.panes.get_mut(&pane_id) {
                if p.alive {
                    need_flush = p.dirty;
                    p.alive = false;
                    p.exit_code = Some(code);
                    p.attention = true;
                    p.master = -1;
                    info = Some(ExitInfo {
                        session: name.to_string(),
                        pane: pane_id,
                        code,
                    });
                }
            }
        }
        if let Some(inf) = info.clone() {
            if need_flush {
                s.flush_frame(pane_id);
            }
            let evt = Evt::new("exit", serde_json::to_value(&inf).unwrap_or(Value::Null));
            send_evt(s, &evt);
        }
    }
    if info.is_some() {
        broadcast_layout(&mut st, name);
    }
}

fn reader_loop(shared: Shared, name: String, pane_id: u32, master: i32, pid: i32) {
    let mut buf = [0u8; 8192];
    loop {
        // 1. Child exited?
        if let Some(code) = reap(pid) {
            finish_pane(&shared, &name, pane_id, code);
            unsafe {
                libc::close(master);
            }
            return;
        }

        // 2. How long may we sleep in poll?
        let now = Instant::now();
        let poll_ms: Option<i32> = {
            let st = lock_state(&shared);
            match st.sessions.get(&name).and_then(|s| s.panes.get(&pane_id)) {
                Some(p) => {
                    if p.dirty {
                        let elapsed = now.saturating_duration_since(p.last_sent);
                        if elapsed >= FRAME_INTERVAL {
                            Some(0)
                        } else {
                            let rem = FRAME_INTERVAL - elapsed;
                            Some((rem.as_millis() as i32).clamp(1, 16))
                        }
                    } else {
                        Some(20)
                    }
                }
                None => None,
            }
        };
        let timeout_ms = match poll_ms {
            Some(t) => t,
            None => {
                // Pane closed or session killed: make sure the process is gone,
                // reap it and release the master fd (owned by this thread).
                for _ in 0..100 {
                    if reap(pid).is_some() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                unsafe {
                    libc::kill(pid, libc::SIGKILL);
                    libc::kill(-pid, libc::SIGHUP);
                }
                let _ = reap_wait(pid);
                unsafe {
                    libc::close(master);
                }
                return;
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
                    let mut st = lock_state(&shared);
                    let mut bell = false;
                    let mut title_changed = false;
                    if let Some(s) = st.sessions.get_mut(&name) {
                        let mut flush = false;
                        {
                            if let Some(p) = s.panes.get_mut(&pane_id) {
                                p.screen.feed(&buf[..n as usize]);
                                p.last_change = Instant::now();
                                let resp = p.screen.take_responses();
                                if !resp.is_empty() && p.master >= 0 {
                                    let _ = write_all_fd(p.master, &resp);
                                }
                                if p.screen.take_bell() {
                                    bell = true;
                                    p.attention = true;
                                }
                                let t = p.screen.title();
                                let nt = if t.is_empty() {
                                    p.shell.clone()
                                } else {
                                    t.to_string()
                                };
                                if nt != p.title {
                                    p.title = nt;
                                    title_changed = true;
                                }
                                p.dirty = true;
                                flush = p.last_sent.elapsed() >= FRAME_INTERVAL;
                            }
                        }
                        if flush {
                            s.flush_frame(pane_id);
                        }
                        if bell {
                            let evt = Evt::new(
                                "bell",
                                serde_json::to_value(PaneEvent {
                                    session: name.clone(),
                                    pane: pane_id,
                                })
                                .unwrap_or(Value::Null),
                            );
                            send_evt(s, &evt);
                        }
                    }
                    if bell || title_changed {
                        broadcast_layout(&mut st, &name);
                    }
                } else if n < 0 {
                    let err = std::io::Error::last_os_error();
                    if err.raw_os_error() == Some(libc::EINTR) {
                        continue;
                    }
                    let code = reap_wait(pid);
                    finish_pane(&shared, &name, pane_id, code);
                    unsafe {
                        libc::close(master);
                    }
                    return;
                } else {
                    let code = reap_wait(pid);
                    finish_pane(&shared, &name, pane_id, code);
                    unsafe {
                        libc::close(master);
                    }
                    return;
                }
            }
        } else if pr == 0 {
            let mut st = lock_state(&shared);
            let need = match st.sessions.get(&name).and_then(|s| s.panes.get(&pane_id)) {
                Some(p) => {
                    p.dirty && p.last_sent.elapsed() >= FRAME_INTERVAL
                }
                None => false,
            };
            if need {
                if let Some(s) = st.sessions.get_mut(&name) {
                    s.flush_frame(pane_id);
                }
            }
        } else {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() != Some(libc::EINTR) {
                let code = reap_wait(pid);
                finish_pane(&shared, &name, pane_id, code);
                unsafe {
                    libc::close(master);
                }
                return;
            }
        }
    }
}

// ---------------------------------------------------------------- layout/persist

/// Broadcast `layout` for one session and persist the world.
fn broadcast_layout(st: &mut ServerState, name: &str) {
    if let Some(s) = st.sessions.get_mut(name) {
        let world = world_of(s);
        let evt = Evt::new("layout", serde_json::to_value(&world).unwrap_or(Value::Null));
        send_evt(s, &evt);
    }
    persist_all(st);
}

/// Broadcast `layout` and reply with the fresh `World`.
fn layout_reply(st: &mut ServerState, id: u64, name: &str) -> Reply {
    broadcast_layout(st, name);
    match world_for(st, name) {
        Some(w) => Reply::ok(id, serde_json::to_value(w).unwrap_or(Value::Null)),
        None => Reply::err(id, format!("no such session: {name}")),
    }
}

#[derive(Serialize, Deserialize)]
struct PersistFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    sessions: BTreeMap<String, PersistSession>,
}

#[derive(Serialize, Deserialize, Default)]
struct PersistSession {
    #[serde(default)]
    camera: Camera,
    #[serde(default)]
    focus: Option<u32>,
    #[serde(default)]
    bookmarks: Vec<Bookmark>,
    #[serde(default)]
    panes: Vec<PersistPane>,
}

#[derive(Serialize, Deserialize, Default)]
struct PersistPane {
    #[serde(default)]
    id: Option<u32>,
    #[serde(default)]
    x: i32,
    #[serde(default)]
    y: i32,
    #[serde(default)]
    cols: u16,
    #[serde(default)]
    rows: u16,
    #[serde(default)]
    shell: String,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    argv: Option<Vec<String>>,
}

fn persist_all(st: &ServerState) {
    if st.suspend_persist {
        return;
    }
    let mut file = PersistFile {
        version: 1,
        sessions: BTreeMap::new(),
    };
    for (name, s) in st.sessions.iter() {
        let ps = PersistSession {
            camera: s.camera,
            focus: s.focus,
            bookmarks: s.bookmarks.clone(),
            panes: s
                .panes
                .values()
                .map(|p| PersistPane {
                    id: Some(p.id),
                    x: p.x,
                    y: p.y,
                    cols: p.cols,
                    rows: p.rows,
                    shell: p.shell.clone(),
                    cwd: p.cwd.clone(),
                    argv: p.argv.clone(),
                })
                .collect(),
        };
        file.sessions.insert(name.clone(), ps);
    }
    let mut bytes = match serde_json::to_vec(&file) {
        Ok(b) => b,
        Err(_) => return,
    };
    bytes.push(b'\n');
    let path = PathBuf::from(&st.state_path);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let tmp = PathBuf::from(format!("{}.tmp.{}", st.state_path, std::process::id()));
    if std::fs::write(&tmp, &bytes).is_ok() && std::fs::rename(&tmp, &path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Restore sessions/panes from the state file. Returns the number of sessions restored
/// (0 when there is no state file). Processes are restarted from shell/cwd/argv.
pub fn restore_from_disk(shared: &Shared) -> Result<usize, String> {
    let (state_path, sock_path, default_shell) = {
        let st = lock_state(shared);
        (st.state_path.clone(), st.sock_path.clone(), st.shell.clone())
    };
    let data = match std::fs::read_to_string(&state_path) {
        Ok(d) => d,
        Err(_) => return Ok(0),
    };
    let file: PersistFile =
        serde_json::from_str(&data).map_err(|e| format!("bad state file {state_path}: {e}"))?;
    if file.version != 0 && file.version != 1 {
        return Err(format!("unsupported state version {}", file.version));
    }
    let prev_suspend = {
        let mut st = lock_state(shared);
        let p = st.suspend_persist;
        st.suspend_persist = true;
        p
    };

    let mut restored = 0usize;
    let mut failure: Option<String> = None;
    'sessions: for (name, ps) in file.sessions.into_iter() {
        let mut sess = Session::new(&name);
        sess.camera = ps.camera;
        sess.bookmarks = ps.bookmarks.clone();
        let mut max_id: Option<u32> = None;
        for (i, pp) in ps.panes.into_iter().enumerate() {
            let id = pp.id.unwrap_or(i as u32);
            let shell = if pp.shell.is_empty() {
                None
            } else {
                Some(pp.shell.clone())
            };
            match spawn_pane(
                id,
                pp.x,
                pp.y,
                pp.cols.max(1),
                pp.rows.max(1),
                shell,
                pp.cwd.clone(),
                pp.argv.clone(),
                Vec::new(),
                &default_shell,
                &sock_path,
            ) {
                Ok(pane) => {
                    max_id = Some(max_id.map_or(id, |m| m.max(id)));
                    sess.panes.insert(id, pane);
                }
                Err(e) => {
                    // Release fds/processes of the panes spawned so far.
                    for (_, p) in sess.panes.iter() {
                        unsafe {
                            libc::kill(-p.pid, libc::SIGHUP);
                            libc::kill(p.pid, libc::SIGHUP);
                            libc::close(p.master);
                        }
                    }
                    failure = Some(format!("restore session '{name}' pane {id}: {e}"));
                    break 'sessions;
                }
            }
        }
        sess.next_pane_id = max_id.map_or(0, |m| m + 1);
        sess.focus = ps
            .focus
            .filter(|f| sess.panes.contains_key(f))
            .or_else(|| sess.panes.keys().next().copied());
        let reader_list: Vec<(u32, i32, i32)> = sess
            .panes
            .values()
            .map(|p| (p.id, p.master, p.pid))
            .collect();
        {
            let mut st = lock_state(shared);
            st.sessions.insert(name.clone(), sess);
        }
        for (id, master, pid) in reader_list {
            start_reader(shared, name.clone(), id, master, pid);
        }
        restored += 1;
    }

    {
        let mut st = lock_state(shared);
        st.suspend_persist = prev_suspend;
    }
    match failure {
        Some(e) => Err(e),
        None => Ok(restored),
    }
}

// ---------------------------------------------------------------- stats

struct SysCpu {
    total: u64,
    idle: u64,
}

fn read_sys_cpu() -> Option<SysCpu> {
    let s = std::fs::read_to_string("/proc/stat").ok()?;
    let line = s.lines().next()?;
    let mut it = line.split_whitespace();
    if it.next()? != "cpu" {
        return None;
    }
    let vals: Vec<u64> = it.filter_map(|x| x.parse().ok()).collect();
    if vals.len() < 4 {
        return None;
    }
    let idle = vals[3] + vals.get(4).copied().unwrap_or(0);
    let total: u64 = vals.iter().take(8).sum();
    Some(SysCpu { total, idle })
}

/// (used_mb, total_mb) from /proc/meminfo.
fn read_mem_mb() -> (u64, u64) {
    let text = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let mut total_kb = 0u64;
    let mut avail_kb = 0u64;
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let key = parts.next().unwrap_or("");
        let val: u64 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        match key {
            "MemTotal:" => total_kb = val,
            "MemAvailable:" => avail_kb = val,
            _ => {}
        }
    }
    let used = total_kb.saturating_sub(avail_kb);
    (used / 1024, total_kb / 1024)
}

/// Parse /proc/<pid>/stat → (ppid, utime + stime in ticks).
fn parse_proc_stat(s: &str) -> Option<(i32, u64)> {
    let rparen = s.rfind(')')?;
    let rest = &s[rparen + 1..];
    let f: Vec<&str> = rest.split_whitespace().collect();
    if f.len() < 13 {
        return None;
    }
    let ppid: i32 = f[1].parse().ok()?;
    let utime: u64 = f[11].parse().ok()?;
    let stime: u64 = f[12].parse().ok()?;
    Some((ppid, utime + stime))
}

/// pid -> (ppid, cpu ticks) for every process on the box.
fn read_proc_tree() -> HashMap<i32, (i32, u64)> {
    let mut tree = HashMap::new();
    let rd = match std::fs::read_dir("/proc") {
        Ok(r) => r,
        Err(_) => return tree,
    };
    for ent in rd.flatten() {
        let name = ent.file_name();
        let s = match name.to_str() {
            Some(s) => s,
            None => continue,
        };
        let pid: i32 = match s.parse() {
            Ok(p) => p,
            Err(_) => continue,
        };
        if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            if let Some((ppid, ticks)) = parse_proc_stat(&stat) {
                tree.insert(pid, (ppid, ticks));
            }
        }
    }
    tree
}

fn children_map(tree: &HashMap<i32, (i32, u64)>) -> HashMap<i32, Vec<i32>> {
    let mut kids: HashMap<i32, Vec<i32>> = HashMap::new();
    for (pid, (ppid, _)) in tree.iter() {
        kids.entry(*ppid).or_default().push(*pid);
    }
    kids
}

/// Sum CPU ticks of `pid` and all its descendants.
fn subtree_ticks(
    pid: i32,
    tree: &HashMap<i32, (i32, u64)>,
    kids: &HashMap<i32, Vec<i32>>,
) -> u64 {
    let mut sum = 0u64;
    let mut stack = vec![pid];
    let mut seen: HashSet<i32> = HashSet::new();
    while let Some(p) = stack.pop() {
        if !seen.insert(p) {
            continue;
        }
        if let Some((_, t)) = tree.get(&p) {
            sum += t;
        }
        if let Some(k) = kids.get(&p) {
            for c in k {
                stack.push(*c);
            }
        }
    }
    sum
}

pub fn start_stats(shared: Shared) {
    let _ = std::thread::Builder::new()
        .name("tadd-stats".into())
        .spawn(move || stats_loop(shared));
}

fn stats_loop(shared: Shared) {
    let ticks_per_sec = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as f64;
    let ncores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1) as f32;
    let mut prev_cpu: Option<SysCpu> = None;
    let mut prev_pane: HashMap<(String, u32), (u64, Instant)> = HashMap::new();
    while !STOP.load(Ordering::SeqCst) {
        std::thread::sleep(STATS_INTERVAL);
        if STOP.load(Ordering::SeqCst) {
            break;
        }
        let cur_cpu = read_sys_cpu();
        let sys_pct = match (&cur_cpu, &prev_cpu) {
            (Some(cur), Some(prev)) => {
                let dt = cur.total.saturating_sub(prev.total) as f64;
                let di = cur.idle.saturating_sub(prev.idle) as f64;
                if dt > 0.0 {
                    ((1.0 - di / dt) * 100.0).clamp(0.0, 100.0 * ncores as f64) as f32
                } else {
                    0.0
                }
            }
            _ => 0.0,
        };
        if cur_cpu.is_some() {
            prev_cpu = cur_cpu;
        }
        let (mem_used_mb, mem_total_mb) = read_mem_mb();
        let tree = read_proc_tree();
        let kids = children_map(&tree);
        let now = Instant::now();

        let mut st = lock_state(&shared);
        if st.sessions.is_empty() {
            continue;
        }
        let mut reports: Vec<Stats> = Vec::new();
        let mut live: HashSet<(String, u32)> = HashSet::new();
        for (sname, s) in st.sessions.iter_mut() {
            let mut per_pane = Vec::with_capacity(s.panes.len());
            for (pid, p) in s.panes.iter_mut() {
                let ticks = if p.alive && p.pid > 0 {
                    subtree_ticks(p.pid, &tree, &kids)
                } else {
                    0
                };
                let key = (sname.clone(), *pid);
                live.insert(key.clone());
                let pct = match prev_pane.get(&key) {
                    Some((prev_ticks, prev_at)) => {
                        let dt = now
                            .saturating_duration_since(*prev_at)
                            .as_secs_f64()
                            .max(0.001);
                        let delta = ticks.saturating_sub(*prev_ticks) as f64;
                        ((delta / (ticks_per_sec * dt)) * 100.0)
                            .clamp(0.0, 100.0 * ncores as f64) as f32
                    }
                    None => 0.0,
                };
                prev_pane.insert(key, (ticks, now));
                p.cpu_pct = pct;
                per_pane.push(PaneStat {
                    pane: *pid,
                    cpu_pct: pct,
                });
            }
            reports.push(Stats {
                session: sname.clone(),
                panes: per_pane,
                cpu_pct: sys_pct,
                mem_used_mb,
                mem_total_mb,
            });
        }
        prev_pane.retain(|k, _| live.contains(k));
        for rep in reports {
            if let Some(s) = st.sessions.get_mut(&rep.session) {
                let evt = Evt::new("stats", serde_json::to_value(&rep).unwrap_or(Value::Null));
                send_evt(s, &evt);
            }
        }
    }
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
    // Persist the world before tearing processes down (SIGTERM path).
    let mut st = st;
    st.suspend_persist = false;
    persist_all(&st);
    for (_, s) in st.sessions.iter() {
        for (_, p) in s.panes.iter() {
            if p.alive && p.pid > 0 {
                unsafe {
                    libc::kill(-p.pid, libc::SIGHUP);
                    libc::kill(p.pid, libc::SIGHUP);
                }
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
        // the attach response precedes event pushes on this connection.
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

fn no_such_session(id: u64, name: &str) -> Reply {
    Reply::err(id, format!("no such session: {name}"))
}

fn no_such_pane(id: u64, pane: u32) -> Reply {
    Reply::err(id, format!("no such pane: {pane}"))
}

fn dispatch(shared: &Shared, conn_id: u64, tx: &mpsc::Sender<Out>, req: &Req) -> Reply {
    match req.method.as_str() {
        "ping" => Reply::ok(req.id, json!({"pong": true, "version": PROTO_VERSION})),

        "session.list" => {
            let st = lock_state(shared);
            let mut sessions: Vec<SessionInfo> = st
                .sessions
                .values()
                .map(|s| {
                    let p0 = s.panes.get(&0).or_else(|| s.panes.values().next());
                    match p0 {
                        Some(p) => SessionInfo {
                            name: s.name.clone(),
                            cols: p.screen.cols() as u16,
                            rows: p.screen.rows() as u16,
                            alive: p.alive,
                            pid: p.pid,
                            shell: p.shell.clone(),
                            title: p.screen.title().to_string(),
                            panes: s.panes.len() as u32,
                        },
                        None => SessionInfo {
                            name: s.name.clone(),
                            cols: 0,
                            rows: 0,
                            alive: false,
                            pid: 0,
                            shell: String::new(),
                            title: String::new(),
                            panes: 0,
                        },
                    }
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
            let mut st = lock_state(shared);
            let removed = st.sessions.remove(&p.session);
            match removed {
                Some(mut s) => {
                    let panes: Vec<(u32, i32, bool)> = s
                        .panes
                        .values()
                        .map(|p| (p.id, p.pid, p.alive))
                        .collect();
                    for (id, pid, alive) in panes {
                        if alive && pid > 0 {
                            unsafe {
                                libc::kill(-pid, libc::SIGHUP);
                                libc::kill(pid, libc::SIGHUP);
                            }
                        }
                        let evt = Evt::new(
                            "exit",
                            serde_json::to_value(ExitInfo {
                                session: p.session.clone(),
                                pane: id,
                                code: 129,
                            })
                            .unwrap_or(Value::Null),
                        );
                        send_evt(&mut s, &evt);
                    }
                    persist_all(&st);
                    Reply::ok(req.id, json!({}))
                }
                None => no_such_session(req.id, &p.session),
            }
        }

        "attach" => {
            let (session, _cols, _rows) = match parse_attach(req) {
                Ok(v) => v,
                Err(e) => return Reply::err(req.id, e),
            };
            let mut st = lock_state(shared);
            let s = match st.sessions.get_mut(&session) {
                Some(s) => s,
                None => return no_such_session(req.id, &session),
            };
            // Canvas geometry is authoritative: attach never resizes a pane.
            let target = if s.panes.contains_key(&0) {
                0
            } else {
                match s.panes.keys().next().copied() {
                    Some(id) => id,
                    None => return Reply::err(req.id, format!("no panes in session: {session}")),
                }
            };
            let frame = match s.current_frame(target) {
                Some(f) => f,
                None => return no_such_pane(req.id, target),
            };
            let world = world_of(s);
            let data = serde_json::to_value(AttachResult {
                frame,
                world: Some(world),
            })
            .unwrap_or(Value::Null);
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
                None => no_such_session(req.id, &p.session),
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
            let mut st = lock_state(shared);
            let s = match st.sessions.get_mut(&p.session) {
                Some(s) => s,
                None => return no_such_session(req.id, &p.session),
            };
            let pane = match s.panes.get_mut(&p.pane) {
                Some(pn) => pn,
                None => return no_such_pane(req.id, p.pane),
            };
            if !pane.alive || pane.master < 0 {
                return Reply::err(req.id, format!("pane not alive: {}", p.pane));
            }
            match write_all_fd(pane.master, &p.data) {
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
            let frame = {
                let s = match st.sessions.get_mut(&p.session) {
                    Some(s) => s,
                    None => return no_such_session(req.id, &p.session),
                };
                let pane = match s.panes.get_mut(&p.pane) {
                    Some(pn) => pn,
                    None => return no_such_pane(req.id, p.pane),
                };
                resize_pane(pane, p.cols, p.rows);
                s.flush_frame(p.pane)
            };
            broadcast_layout(&mut st, &p.session);
            match frame {
                Some(f) => Reply::ok(req.id, json!({"frame": f})),
                None => no_such_pane(req.id, p.pane),
            }
        }

        "snapshot" => {
            let p: SnapshotParams = match parse_params(req) {
                Ok(p) => p,
                Err(e) => return Reply::err(req.id, e),
            };
            let st = lock_state(shared);
            let s = match st.sessions.get(&p.session) {
                Some(s) => s,
                None => return no_such_session(req.id, &p.session),
            };
            let pane = match s.panes.get(&p.pane) {
                Some(pn) => pn,
                None => return no_such_pane(req.id, p.pane),
            };
            let frame = Frame::from_screen_pane(&s.name, p.pane, &pane.screen, pane.seq);
            let snap = if p.scrollback {
                Snapshot {
                    frame,
                    scrollback: pane
                        .screen
                        .scrollback()
                        .iter()
                        .map(|line| line_to_dto(line))
                        .collect(),
                    scrollback_text: pane.screen.text_with_scrollback(),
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
                None => return no_such_session(req.id, &p.session),
            };
            let pane = match s.panes.get(&p.pane) {
                Some(pn) => pn,
                None => return no_such_pane(req.id, p.pane),
            };
            if !pane.alive || pane.pid <= 0 {
                return Reply::err(req.id, format!("pane not alive: {}", p.pane));
            }
            let rc = unsafe { libc::kill(pane.pid, sig) };
            if rc != 0 {
                return Reply::err(
                    req.id,
                    format!("kill failed: {}", std::io::Error::last_os_error()),
                );
            }
            Reply::ok(req.id, json!({}))
        }

        // ------------------------------------------------ S1 world methods

        "world.get" => {
            let p: SessionRef = match parse_params(req) {
                Ok(p) => p,
                Err(e) => return Reply::err(req.id, e),
            };
            let st = lock_state(shared);
            match world_for(&st, &p.session) {
                Some(w) => Reply::ok(req.id, serde_json::to_value(w).unwrap_or(Value::Null)),
                None => no_such_session(req.id, &p.session),
            }
        }

        "camera.set" => {
            let p: CameraSetParams = match parse_params(req) {
                Ok(p) => p,
                Err(e) => return Reply::err(req.id, e),
            };
            let mut st = lock_state(shared);
            match st.sessions.get_mut(&p.session) {
                Some(s) => s.camera = Camera { x: p.x, y: p.y, zoom: p.zoom },
                None => return no_such_session(req.id, &p.session),
            }
            layout_reply(&mut st, req.id, &p.session)
        }

        "pane.new" => {
            let p: PaneNewParams = match parse_params(req) {
                Ok(p) => p,
                Err(e) => return Reply::err(req.id, e),
            };
            do_pane_new(shared, req.id, p)
        }

        "split" => {
            let p: SplitParams = match parse_params(req) {
                Ok(p) => p,
                Err(e) => return Reply::err(req.id, e),
            };
            let np = PaneNewParams {
                session: p.session,
                x: None,
                y: None,
                cols: p.cols,
                rows: p.rows,
                shell: p.shell,
                cwd: p.cwd,
                argv: p.argv,
                env: Vec::new(),
                near: Some(p.near),
                dir: Some(p.dir),
                focus: None,
            };
            do_pane_new(shared, req.id, np)
        }

        "pane.set_geometry" => {
            let p: PaneGeometryParams = match parse_params(req) {
                Ok(p) => p,
                Err(e) => return Reply::err(req.id, e),
            };
            let mut st = lock_state(shared);
            let mut resized = false;
            {
                let s = match st.sessions.get_mut(&p.session) {
                    Some(s) => s,
                    None => return no_such_session(req.id, &p.session),
                };
                let pane = match s.panes.get_mut(&p.pane) {
                    Some(pn) => pn,
                    None => return no_such_pane(req.id, p.pane),
                };
                pane.x = p.x;
                pane.y = p.y;
                if p.cols.max(1) != pane.cols || p.rows.max(1) != pane.rows {
                    resize_pane(pane, p.cols, p.rows);
                    resized = true;
                }
            }
            if resized {
                if let Some(s) = st.sessions.get_mut(&p.session) {
                    s.flush_frame(p.pane);
                }
            }
            layout_reply(&mut st, req.id, &p.session)
        }

        "pane.move" => {
            let p: PaneMoveParams = match parse_params(req) {
                Ok(p) => p,
                Err(e) => return Reply::err(req.id, e),
            };
            let mut st = lock_state(shared);
            {
                let s = match st.sessions.get_mut(&p.session) {
                    Some(s) => s,
                    None => return no_such_session(req.id, &p.session),
                };
                match s.panes.get_mut(&p.pane) {
                    Some(pane) => {
                        pane.x = p.x;
                        pane.y = p.y;
                    }
                    None => return no_such_pane(req.id, p.pane),
                }
            }
            layout_reply(&mut st, req.id, &p.session)
        }

        "pane.close" => {
            let p: PaneRef = match parse_params(req) {
                Ok(p) => p,
                Err(e) => return Reply::err(req.id, e),
            };
            let mut st = lock_state(shared);
            let removed = {
                let s = match st.sessions.get_mut(&p.session) {
                    Some(s) => s,
                    None => return no_such_session(req.id, &p.session),
                };
                match s.panes.remove(&p.pane) {
                    Some(pn) => pn,
                    None => return no_such_pane(req.id, p.pane),
                }
            };
            if removed.alive && removed.pid > 0 {
                unsafe {
                    libc::kill(-removed.pid, libc::SIGHUP);
                    libc::kill(removed.pid, libc::SIGHUP);
                }
            }
            // The reader thread owns the master fd and closes it when it sees
            // the pane vanished from the world.
            if let Some(s) = st.sessions.get_mut(&p.session) {
                if s.focus == Some(p.pane) {
                    s.focus = s
                        .panes
                        .values()
                        .filter(|pn| pn.alive)
                        .map(|pn| pn.id)
                        .min();
                }
            }
            layout_reply(&mut st, req.id, &p.session)
        }

        "pane.focus" => {
            let p: PaneRef = match parse_params(req) {
                Ok(p) => p,
                Err(e) => return Reply::err(req.id, e),
            };
            let mut st = lock_state(shared);
            {
                let s = match st.sessions.get_mut(&p.session) {
                    Some(s) => s,
                    None => return no_such_session(req.id, &p.session),
                };
                match s.panes.get_mut(&p.pane) {
                    Some(pane) => {
                        pane.attention = false;
                        s.focus = Some(p.pane);
                    }
                    None => return no_such_pane(req.id, p.pane),
                }
            }
            layout_reply(&mut st, req.id, &p.session)
        }

        "bookmark.add" => {
            let p: BookmarkAddParams = match parse_params(req) {
                Ok(p) => p,
                Err(e) => return Reply::err(req.id, e),
            };
            if p.name.trim().is_empty() {
                return Reply::err(req.id, "bookmark name is empty");
            }
            if p.name.chars().count() > 32 {
                return Reply::err(req.id, "bookmark name too long (max 32 chars)");
            }
            let mut st = lock_state(shared);
            {
                let s = match st.sessions.get_mut(&p.session) {
                    Some(s) => s,
                    None => return no_such_session(req.id, &p.session),
                };
                let bm = Bookmark {
                    name: p.name.clone(),
                    x: p.x,
                    y: p.y,
                    zoom: p.zoom,
                };
                if let Some(existing) = s.bookmarks.iter_mut().find(|b| b.name == p.name) {
                    *existing = bm;
                } else {
                    s.bookmarks.push(bm);
                }
            }
            layout_reply(&mut st, req.id, &p.session)
        }

        "bookmark.remove" => {
            let p: BookmarkRemoveParams = match parse_params(req) {
                Ok(p) => p,
                Err(e) => return Reply::err(req.id, e),
            };
            let mut st = lock_state(shared);
            let found = {
                let s = match st.sessions.get_mut(&p.session) {
                    Some(s) => s,
                    None => return no_such_session(req.id, &p.session),
                };
                let before = s.bookmarks.len();
                s.bookmarks.retain(|b| b.name != p.name);
                s.bookmarks.len() != before
            };
            if !found {
                return Reply::err(req.id, format!("no such bookmark: {}", p.name));
            }
            layout_reply(&mut st, req.id, &p.session)
        }

        other => Reply::err(req.id, format!("unknown method: {other}")),
    }
}

/// `pane.new` / `split` implementation: resolve geometry, spawn, notify.
fn do_pane_new(shared: &Shared, req_id: u64, p: PaneNewParams) -> Reply {
    let mut st = lock_state(shared);
    let sock_path = st.sock_path.clone();
    let default_shell = st.shell.clone();
    let (x, y, cols, rows, pane_id) = {
        let s = match st.sessions.get(&p.session) {
            Some(s) => s,
            None => return no_such_session(req_id, &p.session),
        };
        let mut cols = p.cols.unwrap_or(80).max(1);
        let mut rows = p.rows.unwrap_or(24).max(1);
        let x;
        let y;
        if let (Some(px), Some(py)) = (p.x, p.y) {
            x = px;
            y = py;
        } else if p.near.is_some() || p.dir.is_some() {
            let near_id = p.near.unwrap_or(0);
            let near = match s.panes.get(&near_id) {
                Some(n) => n,
                None => return no_such_pane(req_id, near_id),
            };
            let dir = p.dir.clone().unwrap_or_else(|| "right".to_string());
            match dir.as_str() {
                "right" => {
                    x = near.x + near.cols as i32 + 1;
                    y = near.y;
                }
                "down" => {
                    x = near.x;
                    y = near.y + near.rows as i32 + 1;
                }
                other => {
                    return Reply::err(
                        req_id,
                        format!("bad dir: {other} (expected right|down)"),
                    )
                }
            }
            if p.cols.is_none() {
                cols = near.cols.max(1);
            }
            if p.rows.is_none() {
                rows = near.rows.max(1);
            }
        } else {
            x = s
                .panes
                .values()
                .map(|pp| pp.x + pp.cols as i32)
                .max()
                .map_or(0, |m| m + 1);
            y = 0;
        }
        (x, y, cols, rows, s.next_pane_id)
    };
    let pane = match spawn_pane(
        pane_id,
        x,
        y,
        cols,
        rows,
        p.shell.clone(),
        p.cwd.clone(),
        p.argv.clone(),
        p.env.clone(),
        &default_shell,
        &sock_path,
    ) {
        Ok(pn) => pn,
        Err(e) => return Reply::err(req_id, e),
    };
    let (master, pid) = (pane.master, pane.pid);
    let make_focus = p.focus.unwrap_or(true);
    {
        let s = match st.sessions.get_mut(&p.session) {
            Some(s) => s,
            None => {
                unsafe {
                    libc::kill(-pid, libc::SIGHUP);
                    libc::kill(pid, libc::SIGHUP);
                    libc::close(master);
                }
                return no_such_session(req_id, &p.session);
            }
        };
        s.panes.insert(pane_id, pane);
        s.next_pane_id = pane_id + 1;
        if make_focus {
            s.focus = Some(pane_id);
        }
    }
    // layout first (new pane is in the world), then its initial frame.
    broadcast_layout(&mut st, &p.session);
    if let Some(s) = st.sessions.get_mut(&p.session) {
        s.flush_frame(pane_id);
    }
    let world = match world_for(&st, &p.session) {
        Some(w) => w,
        None => return no_such_session(req_id, &p.session),
    };
    drop(st);
    start_reader(shared, p.session.clone(), pane_id, master, pid);
    Reply::ok(
        req_id,
        serde_json::to_value(PaneNewResult {
            pane: pane_id,
            world,
        })
        .unwrap_or(Value::Null),
    )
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
        {
            let st = lock_state(shared);
            let s = match st.sessions.get(&p.session) {
                Some(s) => s,
                None => return no_such_session(req.id, &p.session),
            };
            let pane = match s.panes.get(&p.pane) {
                Some(pn) => pn,
                None => return no_such_pane(req.id, p.pane),
            };
            let frame = Frame::from_screen_pane(&s.name, p.pane, &pane.screen, pane.seq);
            if let Some(ref needle) = p.contains {
                let text = if scrollback {
                    pane.screen.text_with_scrollback()
                } else {
                    pane.screen.text()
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
                if Instant::now().saturating_duration_since(pane.last_change)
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
        }
        if start.elapsed() >= timeout {
            let st = lock_state(shared);
            let s = match st.sessions.get(&p.session) {
                Some(s) => s,
                None => return no_such_session(req.id, &p.session),
            };
            let pane = match s.panes.get(&p.pane) {
                Some(pn) => pn,
                None => return no_such_pane(req.id, p.pane),
            };
            let frame = Frame::from_screen_pane(&s.name, p.pane, &pane.screen, pane.seq);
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
