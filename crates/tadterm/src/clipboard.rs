//! Clipboard copy via external tools found in `PATH` (no new crate deps).
//!
//! Preference order: `wl-copy` when a Wayland display is present, else `xclip
//! -selection clipboard`, `xsel -b -i`, and finally `wl-copy` as a last resort.
//! When no tool is available the caller gets a descriptive error to show in
//! the client banner.

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const HINT: &str = "install xclip or wl-clipboard (xclip -selection clipboard / wl-copy)";

fn is_executable(p: &Path) -> bool {
    match std::fs::metadata(p) {
        Ok(m) => m.is_file() && (m.permissions().mode() & 0o111) != 0,
        Err(_) => false,
    }
}

fn find_in_path(name: &str, path_env: &str) -> Option<PathBuf> {
    for dir in path_env.split(':') {
        if dir.is_empty() {
            continue;
        }
        let cand = Path::new(dir).join(name);
        if is_executable(&cand) {
            return Some(cand);
        }
    }
    None
}

/// Candidate `(program, args)` pairs in preference order for the session type.
fn candidates(wayland: bool) -> Vec<(&'static str, &'static [&'static str])> {
    let wl = ("wl-copy", &[][..]);
    let xc = ("xclip", &["-selection", "clipboard"][..]);
    let xs = ("xsel", &["-b", "-i"][..]);
    if wayland {
        vec![wl, xc, xs]
    } else {
        vec![xc, xs, wl]
    }
}

fn run_tool(bin: &Path, args: &[&str], data: &[u8]) -> Result<(), String> {
    // A concurrent fork in a multithreaded process can transiently hold the
    // script open for write (ETXTBSY); retry briefly before giving up.
    let mut child = {
        let mut attempt = 0;
        loop {
            match Command::new(bin)
                .args(args)
                // stdout/stderr to /dev/null: xclip/wl-copy fork a daemon that
                // inherits open pipes and keeps the selection alive; reading a
                // pipe until EOF would block the UI forever.
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                Ok(c) => break c,
                Err(e) if e.raw_os_error() == Some(26) && attempt < 5 => {
                    attempt += 1;
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(e) => return Err(e.to_string()),
            }
        }
    };
    if let Some(mut stdin) = child.stdin.take() {
        // A tool may exit early; ignore the broken pipe and report its status.
        let _ = stdin.write_all(data);
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("exit status {status}"))
    }
}

/// Copy raw bytes using `PATH` and Wayland availability explicitly (testable).
/// Empty bytes clear the clipboard (the tool is invoked with empty stdin).
pub fn copy_bytes_with_env(data: &[u8], path_env: &str, wayland: bool) -> Result<String, String> {
    let mut tried: Vec<String> = Vec::new();
    let mut found_any = false;
    for (prog, args) in candidates(wayland) {
        let Some(bin) = find_in_path(prog, path_env) else {
            continue;
        };
        found_any = true;
        match run_tool(&bin, args, data) {
            Ok(()) => return Ok(prog.to_string()),
            Err(e) => tried.push(format!("{prog}: {e}")),
        }
    }
    if !found_any {
        return Err(format!("clipboard: no xclip/wl-copy in PATH — {HINT}"));
    }
    Err(format!("clipboard: {} failed ({}) — {HINT}", if tried.len() == 1 { "tool" } else { "tools" }, tried.join("; ")))
}

/// Copy `text` using `PATH` and Wayland availability explicitly (testable).
pub fn copy_with_env(text: &str, path_env: &str, wayland: bool) -> Result<String, String> {
    copy_bytes_with_env(text.as_bytes(), path_env, wayland)
}

/// Copy `text` to the system clipboard; returns the tool name on success.
pub fn copy_to_clipboard(text: &str) -> Result<String, String> {
    copy_bytes_to_clipboard(text.as_bytes())
}

/// Copy raw bytes to the system clipboard (S8: OSC 52); returns the tool name.
pub fn copy_bytes_to_clipboard(data: &[u8]) -> Result<String, String> {
    let path_env = std::env::var("PATH").unwrap_or_default();
    let wayland = std::env::var("WAYLAND_DISPLAY")
        .map(|v| !v.is_empty())
        .unwrap_or(false);
    copy_bytes_with_env(data, &path_env, wayland)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_tool(dir: &Path, name: &str, out_file: &Path) {
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" > '{}.args'\ncat > '{}'\n",
            out_file.display(),
            out_file.display()
        );
        let p = dir.join(name);
        std::fs::write(&p, script).unwrap();
        let mut perm = std::fs::metadata(&p).unwrap().permissions();
        perm.set_mode(0o755);
        std::fs::set_permissions(&p, perm).unwrap();
    }

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "tadterm-clip-{}-{}-{}",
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

    #[test]
    fn copies_through_xclip_with_selection_args() {
        let d = tmpdir("xclip");
        let out = d.join("clip.txt");
        fake_tool(&d, "xclip", &out);
        let path_env = d.to_string_lossy().to_string();
        let tool = copy_with_env("hello\nмир", &path_env, false).unwrap();
        assert_eq!(tool, "xclip");
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "hello\nмир");
        assert_eq!(
            std::fs::read_to_string(d.join("clip.txt.args")).unwrap().trim(),
            "-selection clipboard"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn prefers_wl_copy_when_wayland_and_falls_back() {
        let d = tmpdir("wl");
        let out = d.join("clip.txt");
        fake_tool(&d, "wl-copy", &out);
        let path_env = d.to_string_lossy().to_string();
        assert_eq!(copy_with_env("abc", &path_env, true).unwrap(), "wl-copy");
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "abc");
        // Without wayland, xclip is tried first and absent -> wl-copy still works as fallback.
        assert_eq!(copy_with_env("def", &path_env, false).unwrap(), "wl-copy");
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "def");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn copies_raw_bytes_and_empty_clears_clipboard() {
        let d = tmpdir("bytes");
        let out = d.join("clip.bin");
        fake_tool(&d, "xclip", &out);
        let path_env = d.to_string_lossy().to_string();
        assert_eq!(copy_bytes_with_env(&[b'O', b'K', 0x00, 0xff], &path_env, false).unwrap(), "xclip");
        assert_eq!(std::fs::read(&out).unwrap(), vec![b'O', b'K', 0x00, 0xff]);
        // Empty data invokes the tool with empty stdin (clipboard clear).
        assert_eq!(copy_bytes_with_env(b"", &path_env, false).unwrap(), "xclip");
        assert_eq!(std::fs::read(&out).unwrap(), b"");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn failing_tool_falls_back_to_next_and_reports_missing_tools() {
        let d = tmpdir("fail");
        let out = d.join("clip.txt");
        fake_tool(&d, "wl-copy", &out);
        // Failing xclip first: exits non-zero with a message, wl-copy then succeeds.
        let bad = d.join("xclip");
        std::fs::write(&bad, "#!/bin/sh\necho 'cannot open display' >&2\nexit 1\n").unwrap();
        let mut perm = std::fs::metadata(&bad).unwrap().permissions();
        perm.set_mode(0o755);
        std::fs::set_permissions(&bad, perm).unwrap();
        let path_env = d.to_string_lossy().to_string();
        assert_eq!(copy_with_env("zzz", &path_env, false).unwrap(), "wl-copy");
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "zzz");
        let _ = std::fs::remove_dir_all(&d);

        // Empty PATH: descriptive error with a hint.
        let err = copy_with_env("x", "/nonexistent-dir-xyz", false).unwrap_err();
        assert!(err.contains("xclip") && err.contains("wl-copy"), "{err}");
        assert!(err.contains("install"), "{err}");
    }
}
