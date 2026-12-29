#!/usr/bin/env bash
# smoke_s8.sh — S8 part A: OSC 52 clipboard sets reach the frame (capture only).
#   [1] fish pane runs `printf '\e]52;c;SGVsbG8=\a'` -> `snapshot --json`
#       reports frame.osc52 == {target:"c", data:"SGVsbG8="} and osc52_seq > 0
#   [2] second printf with other base64 -> data changes and osc52_seq grows
#   [3] printf with empty data -> frame.osc52.data == "" (clear), seq grows
#   [4] quick regression: smoke_s7 (which itself runs smoke_s6)
# Prints `SMOKE_S8 OK`.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TADD="$ROOT/target/debug/tadd"
CTL="$ROOT/target/debug/taddctl"
FISH="$(command -v fish || true)"

if [[ ! -x "$TADD" || ! -x "$CTL" ]]; then
  echo "smoke_s8: build first: cargo build -p tadd -p taddctl" >&2
  exit 1
fi
if [[ -z "$FISH" ]]; then
  echo "smoke_s8: fish not found" >&2
  exit 1
fi

cd "$ROOT"
TMP="$(mktemp -d /tmp/tadd-s8.XXXXXX)"
SOCK="$TMP/tadd.sock"
STATE="$TMP/world.json"
DAEMON_PID=""

cleanup() {
  if [[ -n "$DAEMON_PID" ]] && kill -0 "$DAEMON_PID" 2>/dev/null; then
    kill "$DAEMON_PID" 2>/dev/null || true
    wait "$DAEMON_PID" 2>/dev/null || true
  fi
  rm -rf "$TMP"
}
trap cleanup EXIT

ctl() { "$CTL" --sock "$SOCK" "$@"; }
json_snap() { "$CTL" --sock "$SOCK" --json snapshot; }

fail() {
  echo "SMOKE_S8 FAIL: $*" >&2
  echo "--- daemon stderr ---" >&2
  cat "$TMP/daemon.err" >&2 2>/dev/null || true
  echo "--- snapshot ---" >&2
  ctl snapshot >&2 2>/dev/null || true
  exit 1
}

# print `seq|target|data` from frame.osc52 (empty fields when absent)
osc52_state() {
  json_snap 2>/dev/null | python3 -c '
import json, sys
f = json.load(sys.stdin)["frame"]
c = f.get("osc52")
seq = f.get("osc52_seq", 0)
if c is None:
    print("%s|none|none" % seq)
else:
    print("%s|%s|%s" % (seq, c.get("target", ""), c.get("data", "")))
' 2>/dev/null || echo "err||"
}

wait_state() { # expected "seq|target|data", tries
  local want="$1" tries="${2:-100}"
  for _ in $(seq 1 "$tries"); do
    if [[ "$(osc52_state)" == "$want" ]]; then
      return 0
    fi
    sleep 0.1
  done
  return 1
}

echo "[0] start daemon (--shell $FISH)"
"$TADD" --socket "$SOCK" --state "$STATE" --shell "$FISH" --cols 80 --rows 24 \
  >"$TMP/daemon.out" 2>"$TMP/daemon.err" &
DAEMON_PID=$!
for _ in $(seq 1 100); do [[ -S "$SOCK" ]] && break; sleep 0.05; done
[[ -S "$SOCK" ]] || fail "socket $SOCK did not appear"
ctl wait --idle 700 --timeout 10000 >/dev/null || fail "fish prompt never settled"

echo "[1] set clipboard 52;c;SGVsbG8= -> frame.osc52.data == SGVsbG8=, seq > 0"
ctl send-line --pane 0 "printf '\\e]52;c;SGVsbG8=\\a'" >/dev/null
wait_state "1|c|SGVsbG8=" 100 || fail "osc52 did not become {c,SGVsbG8=} (got $(osc52_state))"
json_snap >"$TMP/snap.json"
python3 - "$TMP/snap.json" <<'PY' || fail "frame.osc52 != {c,SGVsbG8=}"
import json, sys
f = json.load(open(sys.argv[1]))["frame"]
c = f.get("osc52")
seq = f.get("osc52_seq", 0)
assert c == {"target": "c", "data": "SGVsbG8="}, f"unexpected osc52: {c!r}"
assert seq > 0, f"osc52_seq must be > 0, got {seq}"
print(f"snapshot --json frame.osc52={c} osc52_seq={seq}: OK")
PY
seq1="$(osc52_state | cut -d'|' -f1)"

echo "[2] second set 52;c;V29ybGQ= -> data changes and osc52_seq grows"
ctl send-line --pane 0 "printf '\\e]52;c;V29ybGQ=\\a'" >/dev/null
wait_state "$((seq1 + 1))|c|V29ybGQ=" 100 || fail "second osc52 did not apply (got $(osc52_state))"
json_snap >"$TMP/snap.json"
python3 - "$TMP/snap.json" "$seq1" <<'PY' || fail "second frame.osc52 wrong"
import json, sys
f = json.load(open(sys.argv[1]))["frame"]
c = f.get("osc52")
seq = f.get("osc52_seq", 0)
seq1 = int(sys.argv[2])
assert c == {"target": "c", "data": "V29ybGQ="}, f"unexpected osc52: {c!r}"
assert seq > seq1, f"osc52_seq must grow past {seq1}, got {seq}"
print(f"snapshot --json frame.osc52={c} osc52_seq={seq} (was {seq1}): OK")
PY
seq2="$(osc52_state | cut -d'|' -f1)"

echo "[3] empty data 52;c; -> frame.osc52.data == \"\" (clear), seq grows"
ctl send-line --pane 0 "printf '\\e]52;c;\\a'" >/dev/null
wait_state "$((seq2 + 1))|c|" 100 || fail "empty osc52 clear did not apply (got $(osc52_state))"
json_snap >"$TMP/snap.json"
python3 - "$TMP/snap.json" "$seq2" <<'PY' || fail "empty frame.osc52 wrong"
import json, sys
f = json.load(open(sys.argv[1]))["frame"]
c = f.get("osc52")
seq = f.get("osc52_seq", 0)
seq2 = int(sys.argv[2])
assert c == {"target": "c", "data": ""}, f"unexpected osc52: {c!r}"
assert seq > seq2, f"osc52_seq must grow past {seq2}, got {seq}"
print(f"snapshot --json frame.osc52={c} osc52_seq={seq} (clear): OK")
PY
ctl wait --idle 500 --timeout 5000 >/dev/null || fail "prompt did not return after OSC 52 sets"

echo "[4] quick regression: smoke_s7"
bash "$ROOT/scripts/smoke_s7.sh" >"$TMP/s7.out" 2>&1 || { tail -40 "$TMP/s7.out" >&2; fail "smoke_s7 failed"; }
grep -q "^SMOKE_S7 OK$" "$TMP/s7.out" || { tail -30 "$TMP/s7.out" >&2; fail "SMOKE_S7 OK marker missing"; }
echo "smoke_s7: OK"

echo "SMOKE_S8 OK"
