//! JSON-RPC 2.0 / MCP dispatcher over line-delimited stdio.

use std::io::{self, BufRead, Write};
use std::path::PathBuf;

use serde_json::{json, Value};

use crate::daemon::Daemon;
use crate::tools::{call_tool, tool_list, CallError};
use crate::{DEFAULT_PROTOCOL_VERSION, SERVER_NAME, VERSION};

pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;

const EMPTY_OBJECT: &str = "{}";

/// MCP server state: just the daemon socket handle.
#[derive(Debug, Clone)]
pub struct McpServer {
    daemon: Daemon,
}

impl McpServer {
    pub fn new(sock: impl Into<PathBuf>) -> Self {
        McpServer {
            daemon: Daemon::new(sock),
        }
    }

    pub fn socket(&self) -> &std::path::Path {
        &self.daemon.sock
    }

    /// Read line-delimited JSON-RPC messages from `input`, write responses to
    /// `output`. One message per line; notifications produce no output. Never
    /// panics on malformed input.
    pub fn serve<R: BufRead, W: Write>(&self, mut input: R, mut output: W) -> io::Result<()> {
        let mut buf: Vec<u8> = Vec::new();
        loop {
            buf.clear();
            let n = input.read_until(b'\n', &mut buf)?;
            if n == 0 {
                return Ok(());
            }
            while matches!(buf.last(), Some(b'\n') | Some(b'\r')) {
                buf.pop();
            }
            if buf.is_empty() {
                continue;
            }
            let line = String::from_utf8_lossy(&buf);
            if let Some(resp) = self.handle_line(&line) {
                output.write_all(resp.as_bytes())?;
                output.write_all(b"\n")?;
                output.flush()?;
            }
        }
    }

    /// Handle one JSON-RPC line. Returns the response line (without the
    /// trailing newline), or `None` for notifications / blank input.
    pub fn handle_line(&self, line: &str) -> Option<String> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return None;
        }
        let v: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                return Some(error_response(
                    Value::Null,
                    PARSE_ERROR,
                    &format!("Parse error: {e}"),
                ))
            }
        };
        let obj = match v.as_object() {
            Some(o) => o,
            None => {
                return Some(error_response(
                    Value::Null,
                    INVALID_REQUEST,
                    "Invalid Request: expected a JSON object",
                ))
            }
        };
        let id = obj.get("id").cloned();
        let is_notification = id.is_none();
        let method = match obj.get("method").and_then(|m| m.as_str()) {
            Some(m) => m,
            None => {
                return if is_notification {
                    None
                } else {
                    Some(error_response(
                        id.unwrap_or(Value::Null),
                        INVALID_REQUEST,
                        "Invalid Request: missing `method`",
                    ))
                };
            }
        };
        // Notifications (and any `notifications/*` request) never get a reply.
        if is_notification || method.starts_with("notifications/") {
            return None;
        }
        let id = id.unwrap_or(Value::Null);
        let params = obj.get("params").cloned().unwrap_or(Value::Null);

        match method {
            "initialize" => {
                if !(params.is_null() || params.is_object()) {
                    return Some(error_response(
                        id,
                        INVALID_PARAMS,
                        "Invalid params: expected an object",
                    ));
                }
                let pv = params
                    .get("protocolVersion")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(DEFAULT_PROTOCOL_VERSION);
                let result = json!({
                    "protocolVersion": pv,
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": SERVER_NAME, "version": VERSION}
                });
                Some(ok_response(id, result))
            }
            "ping" => Some(ok_response(id, json!({}))),
            "tools/list" => Some(ok_response(id, tool_list())),
            "tools/call" => Some(self.tools_call(id, &params)),
            other => Some(error_response(
                id,
                METHOD_NOT_FOUND,
                &format!("Method not found: {other}"),
            )),
        }
    }

    fn tools_call(&self, id: Value, params: &Value) -> String {
        let p = match params.as_object() {
            Some(o) => o,
            None => {
                return error_response(
                    id,
                    INVALID_PARAMS,
                    "Invalid params: expected an object with `name` and `arguments`",
                )
            }
        };
        let name = match p.get("name").and_then(|v| v.as_str()) {
            Some(n) if !n.is_empty() => n,
            _ => {
                return error_response(
                    id,
                    INVALID_PARAMS,
                    "Invalid params: `name` must be a non-empty string",
                )
            }
        };
        let empty = serde_json::from_str::<Value>(EMPTY_OBJECT).unwrap_or(Value::Null);
        let args: &Value = match p.get("arguments") {
            None | Some(Value::Null) => &empty,
            Some(v) if v.is_object() => v,
            Some(_) => {
                return error_response(
                    id,
                    INVALID_PARAMS,
                    "Invalid params: `arguments` must be an object",
                )
            }
        };
        match call_tool(&self.daemon, name, args) {
            Ok(text) => ok_response(id, tool_result(&text, false)),
            Err(CallError::InvalidArguments(msg)) => {
                error_response(id, INVALID_PARAMS, &format!("Invalid params: {msg}"))
            }
            Err(e @ CallError::UnknownTool(_)) | Err(e @ CallError::Daemon(_)) => {
                ok_response(id, tool_result(e.message(), true))
            }
        }
    }
}

fn tool_result(text: &str, is_error: bool) -> Value {
    json!({
        "content": [{"type": "text", "text": text}],
        "isError": is_error
    })
}

fn ok_response(id: Value, result: Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string()
}

fn error_response(id: Value, code: i64, message: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {"code": code, "message": message}
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server() -> McpServer {
        // Nothing listens here; only daemon-free paths are exercised.
        McpServer::new("/nonexistent/tadd-mcp-unit-test.sock")
    }

    fn parse(line: &str) -> Value {
        serde_json::from_str(line).expect("response is valid JSON")
    }

    #[test]
    fn initialize_defaults_protocol_version() {
        let s = server();
        let r = parse(&s
            .handle_line(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{},"clientInfo":{"name":"t","version":"0"}}}"#)
            .unwrap());
        assert_eq!(r["jsonrpc"], "2.0");
        assert_eq!(r["id"], 1);
        assert_eq!(r["result"]["protocolVersion"], DEFAULT_PROTOCOL_VERSION);
        assert_eq!(r["result"]["capabilities"]["tools"], json!({}));
        assert_eq!(r["result"]["serverInfo"]["name"], "tadd-mcp");
        assert_eq!(r["result"]["serverInfo"]["version"], "0.1.0");
    }

    #[test]
    fn initialize_echoes_requested_protocol_version() {
        let s = server();
        let r = parse(&s
            .handle_line(r#"{"jsonrpc":"2.0","id":"a","method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#)
            .unwrap());
        assert_eq!(r["id"], "a");
        assert_eq!(r["result"]["protocolVersion"], "2024-11-05");
    }

    #[test]
    fn notifications_get_no_response() {
        let s = server();
        assert!(s
            .handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
            .is_none());
        assert!(s
            .handle_line(r#"{"jsonrpc":"2.0","id":7,"method":"notifications/cancelled"}"#)
            .is_none());
        assert!(s.handle_line("   ").is_none());
    }

    #[test]
    fn ping_returns_empty_object() {
        let s = server();
        let r = parse(&s.handle_line(r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#).unwrap());
        assert_eq!(r["result"], json!({}));
        assert!(r.get("error").is_none());
    }

    #[test]
    fn tools_list_has_all_tools_with_object_schemas() {
        let s = server();
        let r = parse(&s.handle_line(r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#).unwrap());
        let tools = r["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 15);
        assert_eq!(tools.len(), crate::tools::TOOL_NAMES.len());
        for t in tools {
            assert!(t["name"].is_string());
            assert!(!t["description"].as_str().unwrap_or("").is_empty());
            assert_eq!(t["inputSchema"]["type"], "object");
            assert!(t["inputSchema"]["properties"].is_object());
            let props = t["inputSchema"]["properties"].as_object().unwrap();
            if let Some(req) = t["inputSchema"]["required"].as_array() {
                for k in req {
                    let k = k.as_str().unwrap();
                    assert!(props.contains_key(k), "required key {k} not in properties");
                }
            }
        }
    }

    #[test]
    fn unknown_method_is_32601() {
        let s = server();
        let r = parse(&s
            .handle_line(r#"{"jsonrpc":"2.0","id":4,"method":"resources/list"}"#)
            .unwrap());
        assert_eq!(r["error"]["code"], -32601);
        assert!(r["result"].is_null());
    }

    #[test]
    fn broken_json_is_32700_and_server_keeps_working() {
        let s = server();
        let r = parse(&s.handle_line("{not json").unwrap());
        assert_eq!(r["error"]["code"], -32700);
        assert!(r["id"].is_null());
        let p = parse(&s.handle_line(r#"{"jsonrpc":"2.0","id":5,"method":"ping"}"#).unwrap());
        assert_eq!(p["result"], json!({}));
    }

    #[test]
    fn non_object_json_is_invalid_request() {
        let s = server();
        let r = parse(&s.handle_line("[1,2,3]").unwrap());
        assert_eq!(r["error"]["code"], -32600);
    }

    #[test]
    fn missing_method_is_invalid_request() {
        let s = server();
        let r = parse(&s.handle_line(r#"{"jsonrpc":"2.0","id":6}"#).unwrap());
        assert_eq!(r["error"]["code"], -32600);
    }

    #[test]
    fn bad_tools_call_params_are_32602() {
        let s = server();
        for line in [
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":[]}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{}}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":5}}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"tadd_world","arguments":[]}}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"tadd_run","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"tadd_focus","arguments":{"pane":"x"}}}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"tadd_broadcast","arguments":{"panes":"1"}}}"#,
        ] {
            let r = parse(&s.handle_line(line).unwrap());
            assert_eq!(r["error"]["code"], -32602, "line: {line}");
        }
    }

    #[test]
    fn unknown_tool_is_error_result() {
        let s = server();
        let r = parse(&s
            .handle_line(r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"nope","arguments":{}}}"#)
            .unwrap());
        assert_eq!(r["result"]["isError"], true);
        assert_eq!(r["result"]["content"][0]["type"], "text");
        assert!(r["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("unknown tool: nope"));
    }

    #[test]
    fn daemon_unreachable_is_error_result_not_crash() {
        let s = server();
        let r = parse(&s
            .handle_line(r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"tadd_world","arguments":{}}}"#)
            .unwrap());
        assert_eq!(r["result"]["isError"], true);
        let text = r["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("not reachable"), "text: {text}");
        // Server still answers.
        let p = parse(&s.handle_line(r#"{"jsonrpc":"2.0","id":10,"method":"ping"}"#).unwrap());
        assert_eq!(p["result"], json!({}));
    }
}
