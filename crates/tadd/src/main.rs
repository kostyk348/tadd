//! tadd — terminal daemon: PTY worlds, VT screens, JSON-RPC over a Unix socket.

mod pty;
mod server;

use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn default_sock_path() -> PathBuf {
    if let Ok(p) = std::env::var("TADD_SOCK") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir).join("tadd").join("tadd.sock");
        }
    }
    let uid = unsafe { libc::getuid() };
    PathBuf::from(format!("/tmp/tadd-{uid}")).join("tadd.sock")
}

struct Args {
    socket: Option<PathBuf>,
    shell: Option<String>,
    cwd: Option<String>,
    cols: u16,
    rows: u16,
    no_main: bool,
    state: Option<PathBuf>,
    no_restore: bool,
}

fn usage() -> ! {
    eprintln!(
        "usage: tadd [--socket PATH] [--shell PATH] [--cwd DIR] [--cols N] [--rows N] [--no-main]\n\
         \x20           [--state PATH] [--no-restore]"
    );
    std::process::exit(1);
}

fn parse_args() -> Args {
    let mut a = Args {
        socket: None,
        shell: None,
        cwd: None,
        cols: 80,
        rows: 24,
        no_main: false,
        state: None,
        no_restore: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut take_val = |name: &str| -> String {
            match it.next() {
                Some(v) => v,
                None => {
                    eprintln!("tadd: {name} requires a value");
                    std::process::exit(1);
                }
            }
        };
        match arg.as_str() {
            "--socket" => a.socket = Some(PathBuf::from(take_val("--socket"))),
            "--shell" => a.shell = Some(take_val("--shell")),
            "--cwd" => a.cwd = Some(take_val("--cwd")),
            "--cols" => {
                let v = take_val("--cols");
                a.cols = v.parse().unwrap_or_else(|_| {
                    eprintln!("tadd: bad --cols: {v}");
                    std::process::exit(1);
                });
            }
            "--rows" => {
                let v = take_val("--rows");
                a.rows = v.parse().unwrap_or_else(|_| {
                    eprintln!("tadd: bad --rows: {v}");
                    std::process::exit(1);
                });
            }
            "--state" => a.state = Some(PathBuf::from(take_val("--state"))),
            "--no-restore" => a.no_restore = true,
            "--no-main" => a.no_main = true,
            "-h" | "--help" => usage(),
            other => {
                eprintln!("tadd: unknown argument: {other}");
                usage();
            }
        }
    }
    a
}

extern "C" fn on_signal(_sig: libc::c_int) {
    server::STOP.store(true, Ordering::SeqCst);
}

fn install_signals() {
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
        libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
    }
}

fn main() {
    let args = parse_args();
    install_signals();

    let sock = args.socket.clone().unwrap_or_else(default_sock_path);
    let sock_str = sock.to_string_lossy().to_string();
    if let Some(parent) = sock.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            eprintln!("tadd: cannot create {}: {e}", parent.display());
            std::process::exit(1);
        }
    }
    // Remove a stale socket file, refuse to clobber a directory.
    match std::fs::symlink_metadata(&sock) {
        Ok(md) if md.file_type().is_dir() => {
            eprintln!("tadd: {} is a directory", sock.display());
            std::process::exit(1);
        }
        Ok(_) => {
            let _ = std::fs::remove_file(&sock);
        }
        Err(_) => {}
    }

    let listener = match UnixListener::bind(&sock) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("tadd: bind {} failed: {e}", sock.display());
            std::process::exit(1);
        }
    };

    let default_shell = args
        .shell
        .clone()
        .or_else(|| std::env::var("SHELL").ok().filter(|s| !s.is_empty()))
        .unwrap_or_else(|| "/bin/sh".to_string());

    // Default state file: <socket dir>/world.json
    let state_path = args.state.clone().unwrap_or_else(|| {
        sock.parent()
            .map(|p| p.join("world.json"))
            .unwrap_or_else(|| PathBuf::from("world.json"))
    });
    let state_str = state_path.to_string_lossy().to_string();

    let shared = Arc::new(Mutex::new(server::ServerState {
        sessions: std::collections::HashMap::new(),
        sock_path: sock_str.clone(),
        shell: default_shell.clone(),
        state_path: state_str.clone(),
        suspend_persist: false,
        last_screens_save: None,
    }));

    // Restore the persisted world (if any) instead of spawning a fresh main.
    let mut restored = 0usize;
    if !args.no_restore {
        match server::restore_from_disk(&shared) {
            Ok(n) => restored = n,
            Err(e) => eprintln!("tadd: restore failed: {e}"),
        }
    }

    if restored == 0 && !args.no_main {
        let cwd = args
            .cwd
            .clone()
            .or_else(|| std::env::var("HOME").ok().filter(|s| !s.is_empty()));
        if let Err(e) = server::create_session(
            &shared,
            Some("main".to_string()),
            args.shell.clone(),
            cwd,
            args.cols,
            args.rows,
            None,
            Vec::new(),
        ) {
            eprintln!("tadd: cannot create main session: {e}");
            let _ = std::fs::remove_file(&sock);
            std::process::exit(1);
        }
    }

    server::start_stats(shared.clone());

    eprintln!("tadd: listening on {sock_str} (state {state_str})");

    server::serve(shared.clone(), listener);

    std::thread::sleep(Duration::from_millis(10));
}
