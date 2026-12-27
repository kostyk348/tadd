#!/usr/bin/env bash
# smoke_s7.sh — S7 part A: mouse reporting mode bits reach the frame.
#   [1] fish pane runs `printf '\e[?1000h\e[?1006h'` -> `snapshot --json`
#       reports `frame.mouse_mode == 9` (1000 -> bit 1, 1006 -> bit 8)
#   [2] `printf '\e[?1000l\e[?1006l'` -> `frame.mouse_mode == 0`
#   [3] quick regression: smoke_s6 -> SMOKE_S6 OK
# Prints `SMOKE_S7 OK`.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TADD="$ROOT/target/debug/tadd"
CTL="$ROOT/target/debug/taddctl"
FISH="$(command -v fish || true)"

if [[ ! -x "$TADD" || ! -x "$CTL" ]]; then
  echo "smoke_s7: build first: cargo build -p tadd -p taddctl" >&2
  exit 1
fi
if [[ -z "$FISH" ]]; then
  echo "smoke_s7: fish not found" >&2
  exit 1
fi

cd "$ROOT"
TMP="$(mktemp -d /tmp/tadd-s7.XXXXXX)"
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
  echo "SMOKE_S7 FAIL: $*" >&2
  echo "--- daemon stderr ---" >&2
  cat "$TMP/daemon.err" >&2 2>/dev/null || true
  echo "--- snapshot ---" >&2
  ctl snapshot >&2 2>/dev/null || true
  exit 1
}

mouse_mode() {
  json_snap 2>/dev/null | python3 -c 'import json,sys; print(json.load(sys.stdin)["frame"]["mouse_mode"])' 2>/dev/null || echo "err"
}

wait_mouse() { # expected tries
  local want="$1" tries="${2:-100}"
  for _ in $(seq 1 "$tries"); do
    if [[ "$(mouse_mode)" == "$want" ]]; then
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

echo "[1] enable 1000+1006 in the pane -> frame.mouse_mode == 9"
ctl send-line --pane 0 "printf '\\e[?1000h\\e[?1006h'" >/dev/null
wait_mouse 9 100 || fail "frame.mouse_mode did not become 9 (got $(mouse_mode))"
json_snap >"$TMP/snap.json"
python3 - "$TMP/snap.json" <<'PY' || fail "mouse_mode != 9 after ?1000h ?1006h"
import json, sys
f = json.load(open(sys.argv[1]))["frame"]
m = f["mouse_mode"]
assert m == 9, f"expected 9, got {m}"
print(f"snapshot --json frame.mouse_mode={m} (1000|1006): OK")
PY

echo "[2] disable 1000+1006 -> frame.mouse_mode == 0"
ctl send-line --pane 0 "printf '\\e[?1000l\\e[?1006l'" >/dev/null
wait_mouse 0 100 || fail "frame.mouse_mode did not return to 0 (got $(mouse_mode))"
json_snap >"$TMP/snap.json"
python3 - "$TMP/snap.json" <<'PY' || fail "mouse_mode != 0 after ?1000l ?1006l"
import json, sys
f = json.load(open(sys.argv[1]))["frame"]
m = f["mouse_mode"]
assert m == 0, f"expected 0, got {m}"
print(f"snapshot --json frame.mouse_mode={m} (disabled): OK")
PY
ctl wait --idle 500 --timeout 5000 >/dev/null || fail "prompt did not return after mouse toggles"

echo "[3] quick regression: smoke_s6"
bash "$ROOT/scripts/smoke_s6.sh" >"$TMP/s6.out" 2>&1 || { tail -40 "$TMP/s6.out" >&2; fail "smoke_s6 failed"; }
grep -q "^SMOKE_S6 OK$" "$TMP/s6.out" || { tail -30 "$TMP/s6.out" >&2; fail "SMOKE_S6 OK marker missing"; }
echo "smoke_s6: OK"

echo "SMOKE_S7 OK"
