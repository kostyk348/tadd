#!/usr/bin/env bash
# smoke_s0.sh — vertical slice smoke test for tadd + taddctl.
# Spawns a real bash inside the daemon and drives it over the Unix socket.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TADD="$ROOT/target/debug/tadd"
CTL="$ROOT/target/debug/taddctl"

if [[ ! -x "$TADD" || ! -x "$CTL" ]]; then
  echo "smoke_s0: build first: cargo build -p tadd -p taddctl" >&2
  exit 1
fi

TMPDIR_S0="$(mktemp -d /tmp/tadd-s0.XXXXXX)"
SOCK="$TMPDIR_S0/tadd.sock"
DAEMON_PID=""

cleanup() {
  if [[ -n "$DAEMON_PID" ]] && kill -0 "$DAEMON_PID" 2>/dev/null; then
    kill "$DAEMON_PID" 2>/dev/null || true
    wait "$DAEMON_PID" 2>/dev/null || true
  fi
  rm -rf "$TMPDIR_S0"
}
trap cleanup EXIT

fail() {
  echo "SMOKE FAIL: $*" >&2
  echo "--- daemon stderr ---" >&2
  cat "$TMPDIR_S0/daemon.err" >&2 2>/dev/null || true
  exit 1
}

ctl() {
  "$CTL" --sock "$SOCK" "$@"
}

echo "[1] start daemon with /bin/bash"
"$TADD" --socket "$SOCK" --shell /bin/bash --cols 80 --rows 24 \
  >"$TMPDIR_S0/daemon.out" 2>"$TMPDIR_S0/daemon.err" &
DAEMON_PID=$!

for _ in $(seq 1 100); do
  [[ -S "$SOCK" ]] && break
  sleep 0.05
done
[[ -S "$SOCK" ]] || fail "socket $SOCK did not appear"
sleep 0.2

echo "[2] ping / list"
ctl ping | grep -q pong || fail "ping"
LIST="$(ctl list)"
echo "$LIST"
echo "$LIST" | grep -q '^main' || fail "main session missing in list"

echo "[3] snapshot shows the shell prompt"
ctl snapshot > "$TMPDIR_S0/snap0.txt" || fail "snapshot"
head -3 "$TMPDIR_S0/snap0.txt"
grep -q '\$' "$TMPDIR_S0/snap0.txt" || fail "no shell prompt in snapshot"

echo "[4] echo MARKER-\$((6*7)) and wait --contains MARKER-42"
ctl send-line 'echo MARKER-$((6*7))'
ctl wait --contains MARKER-42 --timeout 5000 > "$TMPDIR_S0/wait.txt" || fail "wait MARKER-42"
grep -q 'MARKER-42' "$TMPDIR_S0/wait.txt" || fail "MARKER-42 not in wait output"
echo "MARKER-42 found"

echo "[5] printf A\\nB\\n and check screen"
ctl send-line 'printf "A\nB\n"'
ctl wait --contains B --timeout 5000 >/dev/null || fail "wait B"
ctl snapshot > "$TMPDIR_S0/snap1.txt"
grep -qx 'A' "$TMPDIR_S0/snap1.txt" || fail "line A not on screen"
grep -qx 'B' "$TMPDIR_S0/snap1.txt" || fail "line B not on screen"
echo "A and B on screen"

echo "[6] scrollback"
ctl send-line 'for i in $(seq 1 120); do echo SB-$i; done'
ctl wait --contains SB-120 --timeout 5000 >/dev/null || fail "wait SB-120"
ctl snapshot --scrollback > "$TMPDIR_S0/sb.txt"
grep -qx 'SB-1' "$TMPDIR_S0/sb.txt" || fail "SB-1 not in scrollback"
grep -qx 'SB-120' "$TMPDIR_S0/sb.txt" || fail "SB-120 not in scrollback"
echo "scrollback has SB-1..SB-120 ($(wc -l < "$TMPDIR_S0/sb.txt") lines)"

echo "[7] resize 100x30"
ctl resize --cols 100 --rows 30 || fail "resize"
ctl list | grep -q 'main	100x30	alive' || fail "session not resized to 100x30"
echo "resized to 100x30"

echo "[8] signal term (accepted), then signal kill"
ctl signal term || fail "signal term"
ctl signal kill || fail "signal kill"
for _ in $(seq 1 100); do
  ctl list | grep -q 'main	100x30	dead' && break
  sleep 0.05
done
ctl list | grep -q 'main	100x30	dead' || fail "session did not die after SIGKILL"
echo "session is dead after SIGKILL"

echo "[9] session.kill removes the session"
ctl kill || fail "session.kill"
if ctl list | grep -q '^main'; then fail "main still listed after kill"; fi
if ctl snapshot >/dev/null 2>&1; then fail "snapshot on removed session succeeded"; fi
echo "session removed"

echo "[10] stop daemon via SIGTERM"
kill "$DAEMON_PID"
for _ in $(seq 1 100); do
  kill -0 "$DAEMON_PID" 2>/dev/null || break
  sleep 0.05
done
if kill -0 "$DAEMON_PID" 2>/dev/null; then fail "daemon did not exit on SIGTERM"; fi
wait "$DAEMON_PID" 2>/dev/null || true
DAEMON_PID=""
[[ ! -e "$SOCK" ]] || fail "socket file left behind"
cat "$TMPDIR_S0/daemon.err"

echo "SMOKE OK"
