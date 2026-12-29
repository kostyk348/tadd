//! S5 OSC 8 hyperlink helpers: span lookup on a [`Frame`] and spawning the
//! external opener program (`$TADD_OPEN_CMD`, default `xdg-open`).
//!
//! The opener is spawned directly (`std::process::Command::new(cmd).arg(uri)`,
//! never through a shell) with stdin/stdout/stderr redirected to `/dev/null`;
//! the URI scheme is not validated — the client opens whatever the pane
//! advertised. The child is reaped on a background thread so the UI thread
//! never blocks.

use std::process::{Command, Stdio};

use tadd_proto::Frame;

pub const DEFAULT_OPEN_CMD: &str = "xdg-open";

/// URI of the hyperlink covering pane-local cell `(row, col)`, if any.
pub fn link_at(frame: &Frame, row: usize, col: usize) -> Option<&str> {
    frame
        .links
        .iter()
        .find(|l| {
            l.row as usize == row
                && col >= l.col as usize
                && col < l.col as usize + l.len as usize
        })
        .map(|l| l.uri.as_str())
}

/// Pick the opener command from a `TADD_OPEN_CMD` value (empty/whitespace
/// falls back to `xdg-open`).
pub fn open_command_from(env: Option<&str>) -> String {
    match env {
        Some(v) if !v.trim().is_empty() => v.to_string(),
        _ => DEFAULT_OPEN_CMD.to_string(),
    }
}

/// Opener command from the process environment.
pub fn open_command() -> String {
    open_command_from(std::env::var("TADD_OPEN_CMD").ok().as_deref())
}

/// Spawn `cmd` with `uri` as its single argument (no shell, stdio -> null).
/// Returns as soon as the process is spawned; the child is waited for on a
/// background thread. Spawn errors are returned for the caller's banner.
pub fn spawn_open_with(cmd: &str, uri: &str) -> Result<(), String> {
    let mut child = Command::new(cmd)
        .arg(uri)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("open: {cmd}: {e}"))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Spawn the configured opener for `uri`.
pub fn spawn_open(uri: &str) -> Result<(), String> {
    spawn_open_with(&open_command(), uri)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};
    use tadd_proto::LinkSpan;

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "tadterm-links-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn frame_with_links(links: Vec<LinkSpan>) -> Frame {
        Frame {
            session: "s".into(),
            pane: 1,
            cols: 20,
            rows: 2,
            cursor: [0, 0],
            cursor_visible: false,
            title: "t".into(),
            alt: false,
            app_cursor_keys: false,
            bracketed_paste: false,
            mouse_mode: 0,
            cursor_shape: 0,
            kitty_flags: 0,
            osc52: None,
            osc52_seq: 0,
            links,
            seq: 1,
            scrollback_len: 0,
            cells: Vec::new(),
        }
    }

    #[test]
    fn link_at_finds_covering_spans_and_ignores_gaps() {
        let f = frame_with_links(vec![
            LinkSpan { row: 0, col: 2, len: 4, uri: "https://example.org".into() },
            LinkSpan { row: 0, col: 8, len: 3, uri: "https://two.test".into() },
            LinkSpan { row: 1, col: 0, len: 1, uri: "mailto:a@b".into() },
        ]);
        assert_eq!(link_at(&f, 0, 1), None);
        assert_eq!(link_at(&f, 0, 2), Some("https://example.org"));
        assert_eq!(link_at(&f, 0, 5), Some("https://example.org"));
        assert_eq!(link_at(&f, 0, 6), None);
        assert_eq!(link_at(&f, 0, 8), Some("https://two.test"));
        assert_eq!(link_at(&f, 0, 10), Some("https://two.test"));
        assert_eq!(link_at(&f, 1, 0), Some("mailto:a@b"));
        assert_eq!(link_at(&f, 1, 1), None);
        assert_eq!(link_at(&f, 9, 2), None);
        assert_eq!(link_at(&frame_with_links(vec![]), 0, 0), None);
    }

    #[test]
    fn open_command_env_override_and_default() {
        assert_eq!(open_command_from(None), "xdg-open");
        assert_eq!(open_command_from(Some("")), "xdg-open");
        assert_eq!(open_command_from(Some("   ")), "xdg-open");
        assert_eq!(open_command_from(Some("/tmp/my opener")), "/tmp/my opener");
    }

    #[test]
    fn spawn_error_is_reported() {
        let err = spawn_open_with("/nonexistent/opener-xyz", "https://example.org").unwrap_err();
        assert!(err.contains("/nonexistent/opener-xyz"), "{err}");
    }

    #[test]
    fn spawn_passes_uri_as_single_argument_without_shell() {
        let d = tmpdir("spawn");
        let log = d.join("log.txt");
        let script = d.join("opener.sh");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nprintf '%s|%s\\n' \"$#\" \"$1\" >> '{}'\n",
                log.display()
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perm = std::fs::metadata(&script).unwrap().permissions();
            perm.set_mode(0o755);
            std::fs::set_permissions(&script, perm).unwrap();
        }
        // Quotes and shell metacharacters stay part of the single argument.
        let uri = "https://example.org/a?b=1&c=$(touch pwned);rm -rf";
        spawn_open_with(script.to_str().unwrap(), uri).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut got = String::new();
        while Instant::now() < deadline {
            if let Ok(s) = std::fs::read_to_string(&log) {
                if !s.is_empty() {
                    got = s;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(got.trim_end(), format!("1|{uri}"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
