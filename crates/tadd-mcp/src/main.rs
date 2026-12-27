//! tadd-mcp binary: MCP server over stdio.

use std::io::{self, BufReader, BufWriter};
use std::path::PathBuf;

use tadd_mcp::{resolve_socket, McpServer, VERSION};

const HELP: &str = "\
tadd-mcp — MCP (stdio) server for the tadd terminal daemon

USAGE:
    tadd-mcp [--socket PATH]

OPTIONS:
    --socket PATH   Path to the tadd daemon Unix socket.
                    Default: $TADD_SOCK, else $XDG_RUNTIME_DIR/tadd/tadd.sock,
                    else /tmp/tadd-$UID/tadd.sock
    -h, --help      Show this help and exit

TRANSPORT:
    stdin/stdout, one JSON-RPC 2.0 message per line (newline-delimited).
    Logs go to stderr only. Methods: initialize, notifications/*, ping,
    tools/list, tools/call. Every tool call opens a fresh connection to the
    daemon socket.

TOOLS (all take an optional `session`, default \"main\"):
    tadd_list_sessions   List terminal sessions in the tadd daemon
    tadd_world           World of a session: summary + pretty JSON (panes, camera, focus, broadcast)
    tadd_snapshot        Pane screen text (optionally with scrollback / OSC 8 links)
    tadd_run             Type a command into a pane and wait for output or idle
    tadd_send_keys       Send raw bytes to a pane
    tadd_pane_new        Create a new pane on the canvas
    tadd_split           Split a pane (new pane right of / below it)
    tadd_focus           Focus a pane
    tadd_pane_close      Close a pane (undoable with tadd_undelete)
    tadd_pane_resize     Resize a pane's PTY and screen
    tadd_search          Case-insensitive search over pane output
    tadd_broadcast       Set the broadcast (synchronize-panes) set
    tadd_undelete        Undo close: restore the last closed pane
    tadd_blocks          List command blocks from the OSC 133 journal
    tadd_block           Get one command block (with output) by id
";

fn usage_error(msg: &str) -> ! {
    eprintln!("tadd-mcp: {msg}");
    eprintln!("try `tadd-mcp --help`");
    std::process::exit(2);
}

fn main() {
    let mut sock: Option<PathBuf> = None;
    let mut show_help = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--help" | "-h" => show_help = true,
            "--socket" => match args.next() {
                Some(v) if !v.is_empty() => sock = Some(PathBuf::from(v)),
                Some(_) => usage_error("--socket requires a non-empty PATH"),
                None => usage_error("--socket requires a PATH"),
            },
            other if other.starts_with("--socket=") => {
                let v = &other["--socket=".len()..];
                if v.is_empty() {
                    usage_error("--socket requires a non-empty PATH");
                }
                sock = Some(PathBuf::from(v));
            }
            other => usage_error(&format!("unknown argument: {other}")),
        }
    }
    if show_help {
        print!("{HELP}");
        return;
    }

    let socket = resolve_socket(sock.as_deref());
    eprintln!(
        "tadd-mcp {VERSION}: stdio MCP server, daemon socket {}",
        socket.display()
    );
    let server = McpServer::new(socket);
    let stdin = io::stdin();
    let stdout = io::stdout();
    let reader = BufReader::new(stdin.lock());
    let writer = BufWriter::new(stdout.lock());
    if let Err(e) = server.serve(reader, writer) {
        eprintln!("tadd-mcp: stdio error: {e}");
        std::process::exit(1);
    }
}
