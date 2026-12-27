#!/usr/bin/env bash
# test_mcp.sh — end-to-end check of tadd-mcp (MCP over stdio) against the real
# tadd daemon: initialize, tools/list, tadd_world, tadd_run, tadd_snapshot,
# tadd_search, tadd_split, tadd_list_sessions. Responses are validated by a
# python3 script.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TADD="$ROOT/target/debug/tadd"
MCP="$ROOT/target/debug/tadd-mcp"

if [[ ! -x "$TADD" || ! -x "$MCP" ]]; then
  echo "test_mcp: build first: cargo build -p tadd -p tadd-mcp" >&2
  exit 1
fi

TMP="$(mktemp -d /tmp/tadd-mcp-test.XXXXXX)"
SOCK="$TMP/tadd.sock"
REQ="$TMP/requests.jsonl"
OUT="$TMP/responses.jsonl"
DAEMON_PID=""

cleanup() {
  if [[ -n "$DAEMON_PID" ]] && kill -0 "$DAEMON_PID" 2>/dev/null; then
    kill "$DAEMON_PID" 2>/dev/null || true
    wait "$DAEMON_PID" 2>/dev/null || true
  fi
  rm -rf "$TMP"
}
trap cleanup EXIT

fail() {
  echo "MCP TEST FAIL: $*" >&2
  echo "--- mcp stderr ---" >&2
  cat "$TMP/mcp.err" 2>/dev/null || true
  echo "--- mcp responses ---" >&2
  cat "$OUT" 2>/dev/null || true
  echo "--- daemon stderr ---" >&2
  cat "$TMP/daemon.err" 2>/dev/null || true
  exit 1
}

echo "[0] tadd-mcp --help"
HELP_OUT="$("$MCP" --help)"
for t in tadd_list_sessions tadd_world tadd_snapshot tadd_run tadd_send_keys \
         tadd_pane_new tadd_split tadd_focus tadd_pane_close tadd_pane_resize \
         tadd_search tadd_broadcast tadd_undelete tadd_blocks tadd_block; do
  grep -q "$t" <<<"$HELP_OUT" || fail "--help does not mention $t"
done
grep -q -- '--socket' <<<"$HELP_OUT" || fail "--help does not mention --socket"
echo "help lists all 15 tools and --socket"

echo "[1] start daemon: tadd --shell /bin/sh --cols 80 --rows 24"
"$TADD" --socket "$SOCK" --state "$TMP/world.json" \
  --shell /bin/sh --cols 80 --rows 24 >"$TMP/daemon.out" 2>"$TMP/daemon.err" &
DAEMON_PID=$!
for _ in $(seq 1 100); do
  [[ -S "$SOCK" ]] && break
  sleep 0.05
done
[[ -S "$SOCK" ]] || fail "daemon socket $SOCK did not appear"
sleep 0.3

echo "[2] generate MCP request sequence"
python3 - "$REQ" <<'PY'
import json, sys

req = sys.argv[1]
notif = {"jsonrpc": "2.0", "method": "notifications/initialized"}


def call(i, name, args):
    return {
        "jsonrpc": "2.0",
        "id": i,
        "method": "tools/call",
        "params": {"name": name, "arguments": args},
    }


messages = [
    {
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "test_mcp.sh", "version": "1"},
        },
    },
    notif,
    {"jsonrpc": "2.0", "id": 2, "method": "tools/list"},
    call(3, "tadd_world", {"session": "main"}),
    call(4, "tadd_run", {"command": "echo HELLO-42", "wait_contains": "HELLO-42"}),
    call(5, "tadd_snapshot", {}),
    call(6, "tadd_snapshot", {"scrollback": True}),
    call(7, "tadd_search", {"query": "HELLO-42"}),
    call(8, "tadd_split", {"dir": "right"}),
    call(9, "tadd_list_sessions", {}),
    call(10, "tadd_run", {"command": "printf '\\033]133;A\\033\\\\'; printf '\\033]133;B;cmd=echo BLK-42\\033\\\\'; printf '\\033]133;C\\033\\\\'; echo BLK-42; printf '\\033]133;D;0\\033\\\\'", "idle_ms": 300}),
    call(11, "tadd_blocks", {}),
    call(12, "tadd_block", {"id": "p0-b0"}),
    call(13, "tadd_run", {"command": "printf '\\033]8;;https://smoke.test/m\\aMCPLINK\\033]8;;\\a'", "idle_ms": 400}),
    call(14, "tadd_snapshot", {"links": True}),
]
with open(req, "w") as f:
    for m in messages:
        f.write(json.dumps(m) + "\n")
print(f"wrote {len(messages)} messages to {req}")
PY

echo "[3] run tadd-mcp against the daemon"
"$MCP" --socket "$SOCK" <"$REQ" >"$OUT" 2>"$TMP/mcp.err" || fail "tadd-mcp exited non-zero"

echo "[4] validate responses with python3"
if ! python3 - "$OUT" "$TMP/mcp.err" <<'PY'
import json
import re
import sys

out_path, err_path = sys.argv[1], sys.argv[2]
raw = [l for l in open(out_path).read().splitlines() if l.strip()]
msgs = [json.loads(l) for l in raw]
assert len(raw) == 14, f"expected 14 responses (notification must not be answered), got {len(raw)}"
by_id = {}
for m in msgs:
    assert m.get("jsonrpc") == "2.0", f"bad envelope: {m}"
    assert "id" in m, f"response without id: {m}"
    by_id[m["id"]] = m
assert sorted(by_id) == list(range(1, 15)), f"unexpected ids: {sorted(by_id)}"
print(f"responses: {len(raw)}, ids: {sorted(by_id)}")

stderr = open(err_path).read()
assert "panicked" not in stderr, f"tadd-mcp panicked: {stderr}"
if stderr.strip():
    print("mcp stderr:", stderr.strip().splitlines()[0])


def result(i):
    m = by_id[i]
    assert "error" not in m, f"id {i}: protocol error {m.get('error')}"
    return m["result"]


def text(i):
    r = result(i)
    assert r["content"][0]["type"] == "text", f"id {i}: content[0].type"
    body = r["content"][0]["text"]
    assert r["isError"] is False, f"id {i}: isError true: {body}"
    return body


# initialize
r = result(1)
assert r["serverInfo"] == {"name": "tadd-mcp", "version": "0.1.0"}, r["serverInfo"]
assert r["protocolVersion"] == "2025-06-18", r["protocolVersion"]
assert r["capabilities"] == {"tools": {}}, r["capabilities"]
print("initialize: serverInfo.name=tadd-mcp protocolVersion=2025-06-18 capabilities.tools ok")

# tools/list
tools = result(2)["tools"]
names = sorted(t["name"] for t in tools)
expected = sorted([
    "tadd_list_sessions", "tadd_world", "tadd_snapshot", "tadd_run",
    "tadd_send_keys", "tadd_pane_new", "tadd_split", "tadd_focus",
    "tadd_pane_close", "tadd_pane_resize", "tadd_search", "tadd_broadcast",
    "tadd_undelete", "tadd_blocks", "tadd_block",
])
assert names == expected, f"tools mismatch: {names}"
for t in tools:
    s = t["inputSchema"]
    assert s["type"] == "object", f"{t['name']}: schema type"
    assert isinstance(s["properties"], dict), f"{t['name']}: properties"
    assert isinstance(s.get("required", []), list), f"{t['name']}: required"
    for k in s.get("required", []):
        assert k in s["properties"], f"{t['name']}: required {k} missing from properties"
    assert isinstance(t["description"], str) and t["description"], f"{t['name']}: description"
print("tools/list: 15 tools, every inputSchema is an object schema with known required keys")

# tadd_world
w = text(3)
assert "session: main" in w, f"world summary missing session: {w[:200]}"
assert "panes:" in w and "pane 0:" in w, f"world summary missing panes: {w[:300]}"
start = w.find("{")
assert start >= 0, f"world JSON missing: {w[:200]}"
world = json.loads(w[start:])
assert world["session"] == "main", world["session"]
assert world["panes"] and world["panes"][0]["id"] == 0, world["panes"]
print("tadd_world:", " | ".join(w[:start].strip().splitlines()[:4]))

# tadd_run
run_text = text(4)
run = json.loads(run_text)
assert run["matched"] is True, f"run not matched: {run}"
assert run["reason"] == "contains", f"run reason: {run['reason']}"
assert "HELLO-42" in run["text"], f"run text lacks HELLO-42: {run['text']!r}"
print(f"tadd_run: matched={run['matched']} reason={run['reason']} text has HELLO-42")

# tadd_snapshot (plain)
snap = text(5)
assert "HELLO-42" in snap, f"snapshot lacks HELLO-42:\n{snap}"
assert "--- links ---" not in snap, f"links section leaked into plain snapshot:\n{snap}"
print("tadd_snapshot: HELLO-42 on screen, no links section by default")

# tadd_snapshot (scrollback)
snap_sb = text(6)
assert "HELLO-42" in snap_sb, f"scrollback snapshot lacks HELLO-42:\n{snap_sb}"
print(f"tadd_snapshot(scrollback): HELLO-42 present ({len(snap_sb.splitlines())} lines)")

# tadd_search
found = text(7)
assert "HELLO-42" in found, f"search lacks HELLO-42:\n{found}"
assert re.search(r"pane \d+ line \d+", found), f"search line format: {found}"
assert "matches:" in found, f"search totals missing: {found}"
print("tadd_search:\n  " + "\n  ".join(found.splitlines()[:3]))

# tadd_split
split = text(8)
assert split.startswith("pane 1 "), f"split result: {split}"
assert "cols=" in split and "rows=" in split, f"split geometry: {split}"
print("tadd_split:", split)

# tadd_list_sessions
sessions = text(9)
assert sessions.splitlines()[0].startswith("NAME"), f"sessions table: {sessions}"
assert "main" in sessions and "80x24" in sessions, f"sessions table: {sessions}"
print("tadd_list_sessions:\n  " + "\n  ".join(sessions.splitlines()))

# tadd_run marker command (id 10): shell printed OSC 133 A/C/D around BLK-42
blk_run = json.loads(text(10))
assert blk_run["matched"] is True, f"marker run not matched: {blk_run}"

# tadd_blocks
blocks_txt = text(11).strip().splitlines()
assert blocks_txt, "tadd_blocks returned nothing"
assert blocks_txt[-1].startswith("blocks: "), f"totals line: {blocks_txt[-1]}"
assert re.search(r"^blocks: \d+ \(total \d+\)$", blocks_txt[-1]), blocks_txt[-1]
assert any(re.search(r"^p0-b\d+  pane 0  exit 0  \d+ms  echo BLK-42$", l) for l in blocks_txt[:-1]), blocks_txt
print("tadd_blocks:\n  " + "\n  ".join(blocks_txt))

# tadd_block
card = text(12)
assert "id: p0-b0" in card, f"block card: {card}"
assert "cmd: echo BLK-42" in card, f"block card: {card}"
assert "exit: 0" in card, f"block card: {card}"
assert "--- output ---" in card, f"block card: {card}"
assert "BLK-42" in card, f"block card missing output: {card}"
print("tadd_block: card has id/exit/output BLK-42")

# tadd_snapshot with links: true (id 14) — pane printed an OSC 8 link at id 13.
linked = text(14)
assert "--- links ---" in linked, f"links section missing:\n{linked}"
assert "https://smoke.test/m" in linked, f"link uri missing from links section:\n{linked}"
assert re.search(r"row \d+ col \d+ len \d+ https://smoke\.test/m", linked), \
    f"links section line format:\n{linked}"
print("tadd_snapshot(links): --- links --- has https://smoke.test/m")

print("all checks passed")
PY
then
  fail "response validation failed"
fi

echo "[5] stop daemon"
kill "$DAEMON_PID" 2>/dev/null || true
for _ in $(seq 1 100); do
  kill -0 "$DAEMON_PID" 2>/dev/null || break
  sleep 0.05
done
wait "$DAEMON_PID" 2>/dev/null || true
DAEMON_PID=""

echo "MCP TEST OK"
