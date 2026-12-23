//! Daemon socket path resolution.
//!
//! Order: `--socket PATH` > `$TADD_SOCK` > `$XDG_RUNTIME_DIR/tadd/tadd.sock`
//! > `/tmp/tadd-$UID/tadd.sock`. Empty values are ignored.

use std::path::{Path, PathBuf};

/// Resolve the daemon socket path from the process environment.
pub fn resolve_socket(cli: Option<&Path>) -> PathBuf {
    let tadd_sock = std::env::var("TADD_SOCK").ok();
    let xdg = std::env::var("XDG_RUNTIME_DIR").ok();
    let uid = unsafe { libc::getuid() };
    resolve_socket_from(cli, tadd_sock.as_deref(), xdg.as_deref(), uid)
}

/// Pure resolution logic (testable without touching the environment).
pub fn resolve_socket_from(
    cli: Option<&Path>,
    tadd_sock: Option<&str>,
    xdg_runtime: Option<&str>,
    uid: u32,
) -> PathBuf {
    if let Some(p) = cli {
        if !p.as_os_str().is_empty() {
            return p.to_path_buf();
        }
    }
    if let Some(s) = tadd_sock {
        if !s.is_empty() {
            return PathBuf::from(s);
        }
    }
    if let Some(dir) = xdg_runtime {
        if !dir.is_empty() {
            return PathBuf::from(dir).join("tadd").join("tadd.sock");
        }
    }
    PathBuf::from(format!("/tmp/tadd-{uid}")).join("tadd.sock")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_wins_over_everything() {
        let p = resolve_socket_from(Some(Path::new("/x/y.sock")), Some("/env.sock"), Some("/run"), 1000);
        assert_eq!(p, PathBuf::from("/x/y.sock"));
    }

    #[test]
    fn env_wins_over_xdg_and_tmp() {
        let p = resolve_socket_from(None, Some("/env.sock"), Some("/run"), 1000);
        assert_eq!(p, PathBuf::from("/env.sock"));
    }

    #[test]
    fn xdg_used_when_env_missing() {
        let p = resolve_socket_from(None, None, Some("/run/user/1000"), 1000);
        assert_eq!(p, PathBuf::from("/run/user/1000/tadd/tadd.sock"));
    }

    #[test]
    fn empty_values_are_skipped() {
        let p = resolve_socket_from(None, Some(""), Some(""), 1000);
        assert_eq!(p, PathBuf::from("/tmp/tadd-1000/tadd.sock"));
    }

    #[test]
    fn tmp_fallback_uses_uid() {
        let p = resolve_socket_from(None, None, None, 42);
        assert_eq!(p, PathBuf::from("/tmp/tadd-42/tadd.sock"));
    }

    #[test]
    fn empty_cli_path_falls_through() {
        let p = resolve_socket_from(Some(Path::new("")), Some("/env.sock"), None, 1);
        assert_eq!(p, PathBuf::from("/env.sock"));
    }
}
