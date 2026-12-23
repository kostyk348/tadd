//! One-shot RPC client for the tadd daemon.
//!
//! Each call opens its own Unix-domain socket connection, sends one request
//! line and reads response lines until the reply with `id == 1`. Push events
//! (`{"event": ...}`), blank lines and non-JSON noise are skipped. Nothing in
//! here panics on malformed daemon output.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

/// Handle to the daemon socket (one fresh connection per call).
#[derive(Debug, Clone)]
pub struct Daemon {
    pub sock: PathBuf,
}

impl Daemon {
    pub fn new(sock: impl Into<PathBuf>) -> Self {
        Daemon { sock: sock.into() }
    }

    /// Call one daemon method; returns `data` on `ok:true`, or the daemon's
    /// error string on `ok:false` / transport failure.
    pub fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        call_at(&self.sock, method, params)
    }
}

/// One-shot RPC against an explicit socket path. Never panics.
pub fn call_at(sock: &Path, method: &str, params: Value) -> Result<Value, String> {
    let mut stream = UnixStream::connect(sock)
        .map_err(|e| format!("tadd daemon not reachable at {}: {e}", sock.display()))?;
    let req = json!({"id": 1, "method": method, "params": params});
    let mut line = serde_json::to_string(&req).map_err(|e| format!("encode request: {e}"))?;
    line.push('\n');
    stream
        .write_all(line.as_bytes())
        .map_err(|e| format!("write to daemon: {e}"))?;
    stream.flush().map_err(|e| format!("flush to daemon: {e}"))?;

    let reader = BufReader::new(stream);
    for l in reader.lines() {
        let l = match l {
            Ok(l) => l,
            Err(e) => return Err(format!("read from daemon: {e}")),
        };
        let t = l.trim();
        if t.is_empty() {
            continue;
        }
        let v: Value = match serde_json::from_str(t) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if v.get("event").is_some() {
            continue;
        }
        if v.get("id").and_then(|x| x.as_u64()) != Some(1) {
            continue;
        }
        let ok = v.get("ok").and_then(|x| x.as_bool()).unwrap_or(false);
        if ok {
            return Ok(v.get("data").cloned().unwrap_or(Value::Null));
        }
        let msg = v
            .get("error")
            .and_then(|x| x.as_str())
            .unwrap_or("daemon returned an error")
            .to_string();
        return Err(msg);
    }
    Err("daemon closed the connection before responding".into())
}
