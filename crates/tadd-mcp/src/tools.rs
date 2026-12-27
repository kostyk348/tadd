//! The 15 MCP tools: JSON schemas for `tools/list` and execution against the
//! tadd daemon for `tools/call`.

use serde_json::{json, Value};

use crate::daemon::Daemon;
use crate::render;

/// All tool names, in the order they are advertised.
pub const TOOL_NAMES: [&str; 15] = [
    "tadd_list_sessions",
    "tadd_world",
    "tadd_snapshot",
    "tadd_run",
    "tadd_send_keys",
    "tadd_pane_new",
    "tadd_split",
    "tadd_focus",
    "tadd_pane_close",
    "tadd_pane_resize",
    "tadd_search",
    "tadd_broadcast",
    "tadd_undelete",
    "tadd_blocks",
    "tadd_block",
];

pub fn tool_names() -> &'static [&'static str] {
    &TOOL_NAMES
}

/// Failure modes of a `tools/call`.
#[derive(Debug, Clone)]
pub enum CallError {
    /// No such tool (reported as `isError: true` tool output).
    UnknownTool(String),
    /// Bad/missing tool arguments (reported as JSON-RPC `-32602`).
    InvalidArguments(String),
    /// The daemon refused or could not be reached (`isError: true`).
    Daemon(String),
}

impl CallError {
    pub fn message(&self) -> &str {
        match self {
            CallError::UnknownTool(m) | CallError::InvalidArguments(m) | CallError::Daemon(m) => m,
        }
    }
}

fn inv(msg: impl Into<String>) -> CallError {
    CallError::InvalidArguments(msg.into())
}

fn session_prop() -> Value {
    json!({"type": "string", "description": "Session name (default \"main\")."})
}

fn pane_prop(required: bool) -> Value {
    if required {
        json!({"type": "integer", "minimum": 0, "description": "Pane id inside the session."})
    } else {
        json!({"type": "integer", "minimum": 0, "description": "Pane id (default 0)."})
    }
}

/// `tools/list` payload: name, description and a plain JSON Schema per tool.
pub fn tool_list() -> Value {
    let tools = vec![
        json!({
            "name": "tadd_list_sessions",
            "description": "List terminal sessions in the tadd daemon.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "required": []
            }
        }),
        json!({
            "name": "tadd_world",
            "description": "Get the session world: panes with geometry/state, camera, focus, broadcast. Returns a short summary plus the pretty-printed World JSON.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session": session_prop()
                },
                "required": []
            }
        }),
        json!({
            "name": "tadd_snapshot",
            "description": "Get the text of a pane's screen (optionally including scrollback and OSC 8 hyperlinks).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session": session_prop(),
                    "pane": pane_prop(false),
                    "scrollback": {"type": "boolean", "description": "Include scrollback lines (default false)."},
                    "links": {"type": "boolean", "description": "Append a section listing OSC 8 hyperlink spans (row col len uri) from the visible frame (default false)."}
                },
                "required": []
            }
        }),
        json!({
            "name": "tadd_run",
            "description": "Type a command (with Enter) into a pane, then wait until the screen contains wait_contains or stays idle. Returns JSON {matched, reason, text}.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session": session_prop(),
                    "pane": pane_prop(false),
                    "command": {"type": "string", "description": "Command line to type (Enter is appended)."},
                    "wait_contains": {"type": "string", "description": "Wait until the screen text contains this substring."},
                    "idle_ms": {"type": "integer", "minimum": 0, "description": "Wait for this much quiet time when wait_contains is not given (default 400)."},
                    "timeout_ms": {"type": "integer", "minimum": 0, "description": "Overall wait timeout in ms (default 10000)."}
                },
                "required": ["command"]
            }
        }),
        json!({
            "name": "tadd_send_keys",
            "description": "Send raw bytes (text as-is, no Enter added) to a pane.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session": session_prop(),
                    "pane": pane_prop(false),
                    "text": {"type": "string", "description": "Raw text/bytes to write to the pane's PTY."}
                },
                "required": ["text"]
            }
        }),
        json!({
            "name": "tadd_pane_new",
            "description": "Create a new pane on the session's canvas. Returns the pane id and geometry.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session": session_prop(),
                    "x": {"type": "integer", "description": "World x coordinate in cells (auto when omitted)."},
                    "y": {"type": "integer", "description": "World y coordinate in cells (auto when omitted)."},
                    "cols": {"type": "integer", "minimum": 1, "description": "Pane width in cells (default 80)."},
                    "rows": {"type": "integer", "minimum": 1, "description": "Pane height in cells (default 24)."},
                    "shell": {"type": "string", "description": "Shell to run instead of the default."},
                    "cwd": {"type": "string", "description": "Working directory for the pane."},
                    "argv": {"type": "array", "items": {"type": "string"}, "description": "Explicit argv to spawn instead of an interactive shell."}
                },
                "required": []
            }
        }),
        json!({
            "name": "tadd_split",
            "description": "Split a pane: create a new pane directly to the right of or below it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session": session_prop(),
                    "near": {"type": "integer", "minimum": 0, "description": "Pane to split (default 0)."},
                    "dir": {"type": "string", "enum": ["right", "down"], "description": "Placement of the new pane."},
                    "shell": {"type": "string", "description": "Shell to run instead of the default."},
                    "cwd": {"type": "string", "description": "Working directory for the pane."}
                },
                "required": ["dir"]
            }
        }),
        json!({
            "name": "tadd_focus",
            "description": "Focus a pane (also clears its attention flag).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session": session_prop(),
                    "pane": pane_prop(true)
                },
                "required": ["pane"]
            }
        }),
        json!({
            "name": "tadd_pane_close",
            "description": "Close a pane (undoable with tadd_undelete). Reports how many panes are left.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session": session_prop(),
                    "pane": pane_prop(true)
                },
                "required": ["pane"]
            }
        }),
        json!({
            "name": "tadd_pane_resize",
            "description": "Resize a pane's PTY and screen.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session": session_prop(),
                    "pane": pane_prop(true),
                    "cols": {"type": "integer", "minimum": 1, "description": "New width in cells."},
                    "rows": {"type": "integer", "minimum": 1, "description": "New height in cells."}
                },
                "required": ["pane", "cols", "rows"]
            }
        }),
        json!({
            "name": "tadd_search",
            "description": "Case-insensitive search over pane output (scrollback + visible screen). Returns lines 'pane N line L [SB] text' and a totals line.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session": session_prop(),
                    "query": {"type": "string", "description": "Substring to search for (case-insensitive)."},
                    "pane": {"type": "integer", "minimum": 0, "description": "Restrict the search to one pane."},
                    "limit": {"type": "integer", "minimum": 1, "description": "Max matches to return (default 200, max 1000)."}
                },
                "required": ["query"]
            }
        }),
        json!({
            "name": "tadd_broadcast",
            "description": "Set the broadcast (synchronize-panes) set: input sent to any listed pane goes to all of them. An empty list disables broadcast.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session": session_prop(),
                    "panes": {"type": "array", "items": {"type": "integer", "minimum": 0}, "description": "Pane ids that receive mirrored input."}
                },
                "required": ["panes"]
            }
        }),
        json!({
            "name": "tadd_undelete",
            "description": "Undo close: restore the most recently closed pane (or a given pane id) with its old screen and scrollback.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session": session_prop(),
                    "pane": {"type": "integer", "minimum": 0, "description": "Closed pane id (default: the most recently closed pane)."}
                },
                "required": []
            }
        }),
        json!({
            "name": "tadd_blocks",
            "description": "List recent command blocks from the shell-integration journal (OSC 133), newest first. Returns lines 'id  pane N  exit E  DUR  cmd' and a totals line.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session": session_prop(),
                    "pane": {"type": "integer", "minimum": 0, "description": "Restrict to one pane."},
                    "limit": {"type": "integer", "minimum": 1, "description": "Max blocks to return (default 50, max 500)."}
                },
                "required": []
            }
        }),
        json!({
            "name": "tadd_block",
            "description": "Get one command block (cmd, cwd, exit code, duration, captured output) by its id from the block journal.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session": session_prop(),
                    "id": {"type": "string", "description": "Block id, e.g. \"p0-b7\"."}
                },
                "required": ["id"]
            }
        }),
    ];
    json!({"tools": tools})
}

// ------------------------------------------------------------ arg helpers

fn get<'a>(args: &'a Value, key: &str) -> Option<&'a Value> {
    match args.get(key) {
        None | Some(Value::Null) => None,
        Some(v) => Some(v),
    }
}

fn opt_str(args: &Value, key: &str) -> Result<Option<String>, CallError> {
    match get(args, key) {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(inv(format!("`{key}` must be a string"))),
    }
}

fn req_str(args: &Value, key: &str) -> Result<String, CallError> {
    match opt_str(args, key)? {
        Some(s) => Ok(s),
        None => Err(inv(format!("missing required argument `{key}`"))),
    }
}

fn opt_u64(args: &Value, key: &str) -> Result<Option<u64>, CallError> {
    match get(args, key) {
        None => Ok(None),
        Some(Value::Number(n)) => match n.as_u64() {
            Some(v) => Ok(Some(v)),
            None => Err(inv(format!("`{key}` must be a non-negative integer"))),
        },
        Some(_) => Err(inv(format!("`{key}` must be a non-negative integer"))),
    }
}

fn opt_u32(args: &Value, key: &str) -> Result<Option<u32>, CallError> {
    match opt_u64(args, key)? {
        None => Ok(None),
        Some(v) => u32::try_from(v)
            .map(Some)
            .map_err(|_| inv(format!("`{key}` is out of range for an unsigned 32-bit integer"))),
    }
}

fn req_u32(args: &Value, key: &str) -> Result<u32, CallError> {
    match opt_u32(args, key)? {
        Some(v) => Ok(v),
        None => Err(inv(format!("missing required argument `{key}`"))),
    }
}

fn opt_u16(args: &Value, key: &str) -> Result<Option<u16>, CallError> {
    match opt_u64(args, key)? {
        None => Ok(None),
        Some(v) => u16::try_from(v)
            .map(Some)
            .map_err(|_| inv(format!("`{key}` is out of range for an unsigned 16-bit integer"))),
    }
}

fn req_u16(args: &Value, key: &str) -> Result<u16, CallError> {
    match opt_u16(args, key)? {
        Some(v) => Ok(v),
        None => Err(inv(format!("missing required argument `{key}`"))),
    }
}

/// A positive dimension (cols/rows): schema says minimum 1.
fn opt_dim(args: &Value, key: &str) -> Result<Option<u16>, CallError> {
    match opt_u16(args, key)? {
        Some(0) => Err(inv(format!("`{key}` must be at least 1"))),
        v => Ok(v),
    }
}

fn req_dim(args: &Value, key: &str) -> Result<u16, CallError> {
    match req_u16(args, key)? {
        0 => Err(inv(format!("`{key}` must be at least 1"))),
        v => Ok(v),
    }
}

fn opt_i32(args: &Value, key: &str) -> Result<Option<i32>, CallError> {
    match get(args, key) {
        None => Ok(None),
        Some(Value::Number(n)) => match n.as_i64() {
            Some(v) => i32::try_from(v)
                .map(Some)
                .map_err(|_| inv(format!("`{key}` is out of range for a 32-bit integer"))),
            None => Err(inv(format!("`{key}` must be an integer"))),
        },
        Some(_) => Err(inv(format!("`{key}` must be an integer"))),
    }
}

fn opt_bool(args: &Value, key: &str) -> Result<Option<bool>, CallError> {
    match get(args, key) {
        None => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(inv(format!("`{key}` must be a boolean"))),
    }
}

fn opt_str_vec(args: &Value, key: &str) -> Result<Option<Vec<String>>, CallError> {
    match get(args, key) {
        None => Ok(None),
        Some(Value::Array(a)) => {
            let mut out = Vec::with_capacity(a.len());
            for (i, v) in a.iter().enumerate() {
                match v.as_str() {
                    Some(s) => out.push(s.to_string()),
                    None => return Err(inv(format!("`{key}[{i}]` must be a string"))),
                }
            }
            Ok(Some(out))
        }
        Some(_) => Err(inv(format!("`{key}` must be an array of strings"))),
    }
}

fn opt_u32_vec(args: &Value, key: &str) -> Result<Option<Vec<u32>>, CallError> {
    match get(args, key) {
        None => Ok(None),
        Some(Value::Array(a)) => {
            let mut out = Vec::with_capacity(a.len());
            for (i, v) in a.iter().enumerate() {
                match v.as_u64().and_then(|n| u32::try_from(n).ok()) {
                    Some(n) => out.push(n),
                    None => {
                        return Err(inv(format!(
                            "`{key}[{i}]` must be a non-negative 32-bit integer"
                        )))
                    }
                }
            }
            Ok(Some(out))
        }
        Some(_) => Err(inv(format!("`{key}` must be an array of integers"))),
    }
}

fn session_arg(args: &Value) -> Result<String, CallError> {
    match opt_str(args, "session")? {
        None => Ok("main".to_string()),
        Some(s) if s.is_empty() => Err(inv("`session` must not be empty")),
        Some(s) => Ok(s),
    }
}

fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_else(|_| v.to_string())
}

fn call(d: &Daemon, method: &str, params: Value) -> Result<Value, CallError> {
    d.call(method, params).map_err(CallError::Daemon)
}

// ------------------------------------------------------------ tools

/// Execute one tool. `args` must be a JSON object (or null for `{}`).
pub fn call_tool(d: &Daemon, name: &str, args: &Value) -> Result<String, CallError> {
    if !(args.is_null() || args.is_object()) {
        return Err(inv("`arguments` must be an object"));
    }
    match name {
        "tadd_list_sessions" => tool_list_sessions(d),
        "tadd_world" => tool_world(d, args),
        "tadd_snapshot" => tool_snapshot(d, args),
        "tadd_run" => tool_run(d, args),
        "tadd_send_keys" => tool_send_keys(d, args),
        "tadd_pane_new" => tool_pane_new(d, args),
        "tadd_split" => tool_split(d, args),
        "tadd_focus" => tool_focus(d, args),
        "tadd_pane_close" => tool_pane_close(d, args),
        "tadd_pane_resize" => tool_pane_resize(d, args),
        "tadd_search" => tool_search(d, args),
        "tadd_broadcast" => tool_broadcast(d, args),
        "tadd_undelete" => tool_undelete(d, args),
        "tadd_blocks" => tool_blocks(d, args),
        "tadd_block" => tool_block(d, args),
        other => Err(CallError::UnknownTool(format!("unknown tool: {other}"))),
    }
}

fn tool_list_sessions(d: &Daemon) -> Result<String, CallError> {
    let data = call(d, "session.list", json!({}))?;
    Ok(render::sessions_table(&data))
}

fn tool_world(d: &Daemon, args: &Value) -> Result<String, CallError> {
    let session = session_arg(args)?;
    let data = call(d, "world.get", json!({"session": session}))?;
    Ok(format!("{}\n\n{}", render::world_summary(&data), pretty(&data)))
}

fn tool_snapshot(d: &Daemon, args: &Value) -> Result<String, CallError> {
    let session = session_arg(args)?;
    let pane = opt_u32(args, "pane")?.unwrap_or(0);
    let scrollback = opt_bool(args, "scrollback")?.unwrap_or(false);
    let links = opt_bool(args, "links")?.unwrap_or(false);
    let data = call(
        d,
        "snapshot",
        json!({"session": session, "pane": pane, "scrollback": scrollback}),
    )?;
    let mut text = render::snapshot_text(&data, scrollback);
    if links {
        text.push('\n');
        text.push_str(&render::links_section(&data));
    }
    Ok(text)
}

fn tool_run(d: &Daemon, args: &Value) -> Result<String, CallError> {
    let session = session_arg(args)?;
    let pane = opt_u32(args, "pane")?.unwrap_or(0);
    let command = req_str(args, "command")?;
    let wait_contains = opt_str(args, "wait_contains")?;
    let idle_ms = opt_u64(args, "idle_ms")?;
    let timeout_ms = opt_u64(args, "timeout_ms")?.unwrap_or(10_000);

    let mut bytes = command.as_bytes().to_vec();
    bytes.push(b'\r');
    call(
        d,
        "input",
        json!({"session": session.clone(), "pane": pane, "data": bytes}),
    )?;

    let mut wparams = json!({
        "session": session,
        "pane": pane,
        "timeout_ms": timeout_ms
    });
    match wait_contains {
        Some(ref needle) => {
            wparams["contains"] = json!(needle);
            if let Some(idle) = idle_ms {
                wparams["idle_ms"] = json!(idle);
            }
        }
        None => {
            wparams["idle_ms"] = json!(idle_ms.unwrap_or(400));
        }
    }
    let res = call(d, "wait", wparams)?;
    let matched = res.get("matched").and_then(|v| v.as_bool()).unwrap_or(false);
    let reason = res
        .get("reason")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .to_string();
    let text = match res.get("frame") {
        Some(f) if f.is_object() => render::frame_text(f),
        _ => String::new(),
    };
    Ok(pretty(&json!({
        "matched": matched,
        "reason": reason,
        "text": text
    })))
}

fn tool_send_keys(d: &Daemon, args: &Value) -> Result<String, CallError> {
    let session = session_arg(args)?;
    let pane = opt_u32(args, "pane")?.unwrap_or(0);
    let text = req_str(args, "text")?;
    let bytes = text.as_bytes().to_vec();
    let len = bytes.len();
    call(
        d,
        "input",
        json!({"session": session, "pane": pane, "data": bytes}),
    )?;
    Ok(format!("sent {len} bytes to pane {pane}"))
}

fn tool_pane_new(d: &Daemon, args: &Value) -> Result<String, CallError> {
    let session = session_arg(args)?;
    let mut params = json!({"session": session});
    if let Some(v) = opt_i32(args, "x")? {
        params["x"] = json!(v);
    }
    if let Some(v) = opt_i32(args, "y")? {
        params["y"] = json!(v);
    }
    if let Some(v) = opt_dim(args, "cols")? {
        params["cols"] = json!(v);
    }
    if let Some(v) = opt_dim(args, "rows")? {
        params["rows"] = json!(v);
    }
    if let Some(v) = opt_str(args, "shell")? {
        params["shell"] = json!(v);
    }
    if let Some(v) = opt_str(args, "cwd")? {
        params["cwd"] = json!(v);
    }
    if let Some(v) = opt_str_vec(args, "argv")? {
        params["argv"] = json!(v);
    }
    let data = call(d, "pane.new", params)?;
    Ok(render::pane_result_text(&data))
}

fn tool_split(d: &Daemon, args: &Value) -> Result<String, CallError> {
    let session = session_arg(args)?;
    let near = opt_u32(args, "near")?.unwrap_or(0);
    let dir = req_str(args, "dir")?;
    if dir.trim().is_empty() {
        return Err(inv("`dir` must not be empty"));
    }
    let mut params = json!({"session": session, "near": near, "dir": dir});
    if let Some(v) = opt_dim(args, "cols")? {
        params["cols"] = json!(v);
    }
    if let Some(v) = opt_dim(args, "rows")? {
        params["rows"] = json!(v);
    }
    if let Some(v) = opt_str(args, "shell")? {
        params["shell"] = json!(v);
    }
    if let Some(v) = opt_str(args, "cwd")? {
        params["cwd"] = json!(v);
    }
    if let Some(v) = opt_str_vec(args, "argv")? {
        params["argv"] = json!(v);
    }
    let data = call(d, "split", params)?;
    Ok(render::pane_result_text(&data))
}

fn tool_focus(d: &Daemon, args: &Value) -> Result<String, CallError> {
    let session = session_arg(args)?;
    let pane = req_u32(args, "pane")?;
    let data = call(d, "pane.focus", json!({"session": session, "pane": pane}))?;
    let focus = data
        .get("focus")
        .and_then(|v| v.as_u64())
        .unwrap_or(pane as u64);
    Ok(format!("focused pane {focus}"))
}

fn tool_pane_close(d: &Daemon, args: &Value) -> Result<String, CallError> {
    let session = session_arg(args)?;
    let pane = req_u32(args, "pane")?;
    let data = call(d, "pane.close", json!({"session": session, "pane": pane}))?;
    let left = data
        .get("panes")
        .and_then(|v| v.as_array())
        .map(|a| a.len())
        .unwrap_or(0);
    Ok(format!("closed pane {pane}; panes left: {left}"))
}

fn tool_pane_resize(d: &Daemon, args: &Value) -> Result<String, CallError> {
    let session = session_arg(args)?;
    let pane = req_u32(args, "pane")?;
    let cols = req_dim(args, "cols")?;
    let rows = req_dim(args, "rows")?;
    call(
        d,
        "resize",
        json!({"session": session, "pane": pane, "cols": cols, "rows": rows}),
    )?;
    Ok(format!("pane {pane} resized to {cols}x{rows}"))
}

fn tool_search(d: &Daemon, args: &Value) -> Result<String, CallError> {
    let session = session_arg(args)?;
    let query = req_str(args, "query")?;
    let pane = opt_u32(args, "pane")?;
    let limit = match opt_u32(args, "limit")? {
        Some(0) => return Err(inv("`limit` must be at least 1")),
        v => v,
    };
    let mut params = json!({"session": session, "query": query});
    if let Some(p) = pane {
        params["pane"] = json!(p);
    }
    if let Some(l) = limit {
        params["limit"] = json!(l);
    }
    let data = call(d, "search", params)?;
    Ok(render::search_text(&data))
}

fn tool_broadcast(d: &Daemon, args: &Value) -> Result<String, CallError> {
    let session = session_arg(args)?;
    let panes = match opt_u32_vec(args, "panes")? {
        Some(v) => v,
        None => return Err(inv("missing required argument `panes`")),
    };
    let data = call(
        d,
        "broadcast.set",
        json!({"session": session, "panes": panes}),
    )?;
    let active: Vec<u32> = match data.get("broadcast").and_then(|v| v.as_array()) {
        Some(a) => a
            .iter()
            .filter_map(|v| v.as_u64().and_then(|n| u32::try_from(n).ok()))
            .collect(),
        None => panes,
    };
    Ok(render::broadcast_line(&active))
}

fn tool_undelete(d: &Daemon, args: &Value) -> Result<String, CallError> {
    let session = session_arg(args)?;
    let mut params = json!({"session": session});
    if let Some(pane) = opt_u32(args, "pane")? {
        params["pane"] = json!(pane);
    }
    let data = call(d, "pane.undelete", params)?;
    Ok(render::pane_result_text(&data))
}

fn tool_blocks(d: &Daemon, args: &Value) -> Result<String, CallError> {
    let session = session_arg(args)?;
    let mut params = json!({"session": session});
    if let Some(pane) = opt_u32(args, "pane")? {
        params["pane"] = json!(pane);
    }
    if let Some(limit) = opt_u32(args, "limit")? {
        if limit == 0 {
            return Err(inv("`limit` must be at least 1"));
        }
        params["limit"] = json!(limit);
    }
    let data = call(d, "blocks.list", params)?;
    Ok(render::blocks_text(&data))
}

fn tool_block(d: &Daemon, args: &Value) -> Result<String, CallError> {
    let session = session_arg(args)?;
    let id = req_str(args, "id")?;
    if id.trim().is_empty() {
        return Err(inv("`id` must not be empty"));
    }
    let data = call(
        d,
        "block.get",
        json!({"session": session, "id": id}),
    )?;
    Ok(render::block_text(&data))
}
