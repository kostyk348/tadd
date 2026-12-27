# tadd-mcp

MCP server (stdio, JSON-RPC 2.0, one message per line) that exposes a running
`tadd` terminal daemon to AI agents: list sessions, inspect the world, read
pane screens, run commands, split/create/focus/close/resize panes, search pane
output, set broadcast input, undo pane close, and inspect command blocks
(command, cwd, exit code, duration, captured output) from the OSC 133 journal.

Only `serde_json` and `libc` are used; the daemon wire format is handled as
plain JSON. Logs go to **stderr** only, stdout carries JSON-RPC responses.

## Build

```sh
cargo build -p tadd-mcp          # target/debug/tadd-mcp
cargo test  -p tadd-mcp          # unit tests + mock-daemon integration tests
scripts/test_mcp.sh              # end-to-end against the real daemon
```

## Run

```sh
tadd-mcp                      # MCP server on stdio
tadd-mcp --socket /path/tadd.sock
tadd-mcp --help
```

Daemon socket resolution, first match wins:

1. `--socket PATH`
2. `$TADD_SOCK`
3. `$XDG_RUNTIME_DIR/tadd/tadd.sock`
4. `/tmp/tadd-$UID/tadd.sock`

Every tool call opens a **fresh** Unix-socket connection to the daemon, sends
`{"id":1,"method":...,"params":...}\n`, reads lines until the response with
`id == 1` (pushing `event` lines are skipped) and closes the connection. No
state is kept between calls.

The `tadd` daemon must be running (e.g. `tadd --shell /bin/sh --cols 80 --rows 24`)
for tools to work; if it is not reachable the tool result comes back with
`isError: true` and a message instead of crashing the server.

## Connecting an MCP client

The client only needs the binary and (optionally) the socket path via
`TADD_SOCK`. Example configuration (Claude Desktop / Claude Code style):

```json
{
  "mcpServers": {
    "tadd": {
      "command": "/home/lain/.hermes/profiles/forgessa/workspace/repos/tadd/target/debug/tadd-mcp",
      "args": [],
      "env": {
        "TADD_SOCK": "/run/user/1000/tadd/tadd.sock"
      }
    }
  }
}
```

`TADD_SOCK` can be omitted when the daemon uses the default socket path; the
path may also be passed explicitly:

```json
{
  "mcpServers": {
    "tadd": {
      "command": "tadd-mcp",
      "args": ["--socket", "/run/user/1000/tadd/tadd.sock"]
    }
  }
}
```

Any MCP client that speaks stdio works the same way: spawn `tadd-mcp`, write
one JSON-RPC message per line to its stdin, read one response line per request
from its stdout (`initialize` → `notifications/initialized` → `tools/list` →
`tools/call`).

## Protocol

* `initialize` → `{"protocolVersion": <from request or "2025-06-18">, "capabilities": {"tools": {}}, "serverInfo": {"name": "tadd-mcp", "version": "0.1.0"}}`
* `notifications/*` (any message without `id`) → no response
* `ping` → `{}`
* `tools/list` → `{"tools": [{"name", "description", "inputSchema"}, ...]}`
* `tools/call` `{name, arguments}` → `{"content": [{"type": "text", "text": "..."}], "isError": false|true}`
* unknown method → error `-32601`; broken JSON → `-32700`; bad params / bad
  tool arguments → `-32602`; unknown tool and daemon errors → `isError: true`
  with the error text.

All tools accept an optional `session` argument (default `"main"`).

`tadd_snapshot` with `links: true` keeps the plain screen text and appends:

```
--- links ---
row 0 col 12 len 8 https://example.org/a
```

The spans come from `Frame.links` (the daemon's OSC 8 hyperlink runs on the
visible screen); with `scrollback: true` the scrollback text is still used for
the screen part. The tool count stays 15 — `links` is just another optional
argument.

## Tools

| name | arguments | what it does |
|---|---|---|
| `tadd_list_sessions` | `{}` | `session.list` → text table of sessions |
| `tadd_world` | `{session?}` | `world.get` → short summary + pretty World JSON (panes, camera, focus, broadcast) |
| `tadd_snapshot` | `{session?, pane?, scrollback?, links?}` | `snapshot` → screen text (or `scrollback_text` when `scrollback: true`); `links: true` appends a `--- links ---` section with one `row R col C len L uri` line per OSC 8 hyperlink span on the visible frame (`(no links)` when there are none) |
| `tadd_run` | `{session?, pane?, command, wait_contains?, idle_ms?, timeout_ms?}` | `input` (`command` + `\r`) then `wait` (contains or idle; default idle 400 ms, timeout 10000 ms) → JSON `{matched, reason, text}` |
| `tadd_send_keys` | `{session?, pane?, text}` | `input` raw bytes (no Enter added) |
| `tadd_pane_new` | `{session?, x?, y?, cols?, rows?, shell?, cwd?, argv?}` | `pane.new` → `pane <id> x=<x> y=<y> cols=<cols> rows=<rows>` |
| `tadd_split` | `{session?, near?, dir, shell?, cwd?}` | `split` (`near` default 0, `dir` `right`\|`down`) → `pane <id>` + geometry |
| `tadd_focus` | `{session?, pane}` | `pane.focus` |
| `tadd_pane_close` | `{session?, pane}` | `pane.close` → `closed pane N; panes left: M` |
| `tadd_pane_resize` | `{session?, pane, cols, rows}` | `resize` for that pane |
| `tadd_search` | `{session?, query, pane?, limit?}` | `search` → `pane N line L [SB] text` lines + `matches: K (total T)` |
| `tadd_broadcast` | `{session?, panes: [u32]}` | `broadcast.set` (empty list disables) → `broadcast: [..]` / `broadcast: off` |
| `tadd_undelete` | `{session?, pane?}` | `pane.undelete` → restored pane id + geometry |
| `tadd_blocks` | `{session?, pane?, limit?}` | `blocks.list` → `id  pane N  exit E  DUR  cmd` lines + `blocks: K (total T)` |
| `tadd_block` | `{session?, id}` | `block.get` → block card (cmd, cwd, exit, duration) + captured output |

Example tool call (as sent by an MCP client):

```json
{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"tadd_run","arguments":{"command":"echo HELLO-42","wait_contains":"HELLO-42"}}}
```

Response:

```json
{"jsonrpc":"2.0","id":4,"result":{"content":[{"type":"text","text":"{\n  \"matched\": true,\n  \"reason\": \"contains\",\n  \"text\": \"...HELLO-42...\"\n}"}],"isError":false}}
```

## Tests

* `crates/tadd-mcp/tests/mcp_stdio.rs` spawns the real binary against a mock
  daemon (`UnixListener` in a temp dir) and checks `initialize`, `tools/list`
  (all 15 tools, valid object schemas), `tools/call` for every tool,
  argument defaults/overrides, unknown method/tool, malformed JSON, bad
  params, daemon errors, unreachable daemon, `--help`, `TADD_SOCK` and clean
  exit on stdin EOF.
* `scripts/test_mcp.sh` starts a real `target/debug/tadd --shell /bin/sh`, feeds
  a fixed stdin sequence to `target/debug/tadd-mcp` and validates the
  responses with python3: `initialize`, `tools/list` (15 tools), `tadd_world`,
  `tadd_run` (`echo HELLO-42` + `wait_contains`), `tadd_snapshot` (plain,
  scrollback, and `links: true` after printing an OSC 8 link from the pane),
  `tadd_search`, `tadd_split`, `tadd_list_sessions`, `tadd_blocks`,
  `tadd_block` (after emitting OSC 133 markers from the shell).
