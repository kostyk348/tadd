//! tadd-mcp — MCP (stdio) server exposing the tadd daemon to AI agents.
//!
//! Transport: stdin/stdout, one JSON-RPC 2.0 message per line; logs go to
//! stderr only. Every tool call opens a fresh Unix-domain-socket connection to
//! the tadd daemon, sends `{"id":1,"method":...,"params":...}\n`, reads lines
//! until the response with `id == 1` (pushing events are skipped) and closes
//! it again.
//!
//! The crate intentionally depends only on `serde_json` and `libc`: the daemon
//! wire format is handled as plain JSON values, not via `tadd-proto`.

pub mod daemon;
pub mod render;
pub mod server;
pub mod socket;
pub mod tools;

pub const VERSION: &str = "0.1.0";
pub const SERVER_NAME: &str = "tadd-mcp";
/// MCP protocol revision used when the client does not ask for a specific one.
pub const DEFAULT_PROTOCOL_VERSION: &str = "2025-06-18";

pub use daemon::Daemon;
pub use server::McpServer;
pub use socket::resolve_socket;
pub use tools::{tool_list, tool_names};
