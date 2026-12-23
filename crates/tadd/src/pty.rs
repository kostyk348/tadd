//! PTY spawning for the tadd daemon (forkpty + exec).

use std::ffi::CString;
use std::io;
use std::os::raw::c_char;
use std::ptr;

pub struct SpawnOpts {
    pub argv: Vec<String>,
    pub cwd: Option<String>,
    pub cols: u16,
    pub rows: u16,
    pub env_extra: Vec<(String, String)>,
    pub sock_path: String,
}

/// Spawn `opts.argv` on a fresh PTY. Returns (master_fd, child_pid).
/// The child inherits the daemon's environment plus TERM/COLORTERM/TADD/TADD_SOCK.
pub fn spawn(opts: &SpawnOpts) -> io::Result<(i32, i32)> {
    if opts.argv.is_empty() || opts.argv[0].is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "empty argv"));
    }

    // Prepare everything before fork: the child only performs libc calls.
    let mut argv_c: Vec<CString> = Vec::with_capacity(opts.argv.len());
    for a in &opts.argv {
        argv_c.push(
            CString::new(a.as_str()).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidInput, "argv contains NUL")
            })?,
        );
    }
    let cwd_c: Option<CString> = match &opts.cwd {
        Some(d) if !d.is_empty() => Some(
            CString::new(d.as_str())
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "cwd contains NUL"))?,
        ),
        _ => None,
    };

    let mut envs: Vec<(CString, CString)> = Vec::new();
    let mut push_env = |k: &str, v: &str| -> io::Result<()> {
        let kc = CString::new(k).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "env"))?;
        let vc =
            CString::new(v).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "env"))?;
        envs.push((kc, vc));
        Ok(())
    };
    push_env("TERM", "xterm-256color")?;
    push_env("COLORTERM", "truecolor")?;
    push_env("TADD", "1")?;
    push_env("TADD_SOCK", &opts.sock_path)?;
    for (k, v) in &opts.env_extra {
        push_env(k, v)?;
    }

    let mut ptrs: Vec<*const c_char> = Vec::with_capacity(argv_c.len() + 1);
    for c in &argv_c {
        ptrs.push(c.as_ptr());
    }
    ptrs.push(ptr::null());

    let ws = libc::winsize {
        ws_row: opts.rows.max(1),
        ws_col: opts.cols.max(1),
        ws_xpixel: 0,
        ws_ypixel: 0,
    };

    let mut master: libc::c_int = -1;
    let pid = unsafe {
        libc::forkpty(
            &mut master,
            ptr::null_mut(),
            ptr::null(),
            &ws as *const libc::winsize,
        )
    };
    if pid < 0 {
        return Err(io::Error::last_os_error());
    }

    if pid == 0 {
        // ------ child ------
        unsafe {
            libc::signal(libc::SIGPIPE, libc::SIG_DFL);
            libc::signal(libc::SIGTERM, libc::SIG_DFL);
            libc::signal(libc::SIGINT, libc::SIG_DFL);
            if let Some(ref d) = cwd_c {
                if libc::chdir(d.as_ptr()) != 0 {
                    libc::_exit(126);
                }
            }
            for (k, v) in &envs {
                libc::setenv(k.as_ptr(), v.as_ptr(), 1);
            }
            libc::execvp(argv_c[0].as_ptr(), ptrs.as_ptr());
            libc::_exit(127);
        }
    }

    Ok((master, pid))
}
