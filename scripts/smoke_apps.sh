#!/usr/bin/env bash
# smoke_apps.sh — real programs inside tadd: fish + vim + htop.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TADD="$ROOT/target/debug/tadd"
CTL="$ROOT/target/debug/taddctl"

TMP="$(mktemp -d /tmp/tadd-apps.XXXXXX)"
SOCK="$TMP/tadd.sock"
VIMFILE="$TMP/vim-test.txt"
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
  echo "APPS FAIL: $*" >&2
  cat "$TMP/daemon.err" >&2 2>/dev/null || true
  exit 1
}

ctl() { "$CTL" --sock "$SOCK" "$@"; }

echo "[1] daemon with fish in $TMP"
"$TADD" --socket "$SOCK" --shell /usr/bin/fish --cols 120 --rows 30 --cwd "$TMP" \
  >"$TMP/daemon.out" 2>"$TMP/daemon.err" &
DAEMON_PID=$!
for _ in $(seq 1 100); do [[ -S "$SOCK" ]] && break; sleep 0.05; done
[[ -S "$SOCK" ]] || fail "no socket"
ctl wait --idle 500 --timeout 5000 >/dev/null || fail "fish prompt wait"
ctl snapshot > "$TMP/snap_fish.txt"
head -5 "$TMP/snap_fish.txt"
PROMPT="$(grep -m1 'lain@.*>' "$TMP/snap_fish.txt" | sed 's/[[:space:]]*$//')"
[[ -n "$PROMPT" ]] || fail "no fish prompt line"
echo "prompt: $PROMPT"

echo "[2] child env"
ctl send-line 'echo ENVCHECK TERM=$TERM COLORTERM=$COLORTERM TADD=$TADD SOCK=$TADD_SOCK'
ENVOUT="$(ctl wait --contains 'ENVCHECK TERM=' --timeout 5000)"
echo "$ENVOUT" | grep -q 'TERM=xterm-256color COLORTERM=truecolor TADD=1 SOCK='"$SOCK" || fail "env wrong"
echo "$ENVOUT" | grep -m1 'TERM=xterm' | tail -1

echo "[3] vim -u NONE"
ctl send-line "vim -u NONE $VIMFILE"
ctl wait --contains '~' --timeout 5000 >/dev/null || fail "vim screen"
sleep 0.3
vim_snap="$(ctl snapshot)"
echo "$vim_snap" | head -4
echo "$vim_snap" | grep -q '^~$' || fail "no ~ lines from vim"
ctl snapshot --json | grep -q '"alt":true' || fail "vim did not use alt screen"
echo "vim alt-screen title: $(ctl list | awk -F'\t' '{print $6}')"

ctl send-line ':q!'
ctl wait --contains "$PROMPT" --timeout 5000 >/dev/null || fail "did not return to fish after vim"
echo "vim quit -> fish prompt back"

echo "[4] htop"
ctl send-line 'htop'
ctl wait --contains 'PID USER' --timeout 5000 >/dev/null || fail "htop did not draw"
sleep 0.5
htop_snap="$(ctl snapshot)"
echo "$htop_snap" | head -8
echo "$htop_snap" | grep -q 'Mem\[' || fail "no Mem line in htop"
echo "$htop_snap" | grep -q 'Load average:' || fail "no Load average in htop"
ctl snapshot --json | grep -q '"alt":true' || fail "htop not alt screen"
echo "htop screen OK"

ctl send 'q'
ctl wait --contains "$PROMPT" --timeout 5000 >/dev/null || fail "did not return to fish after htop"
sleep 0.3
ctl send-line 'echo BACK-42'
ctl wait --contains 'BACK-42' --timeout 5000 >/dev/null || fail "fish not responding after htop"
echo "htop quit -> fish works (BACK-42)"

echo "[5] SIGTERM cleans up"
kill "$DAEMON_PID"
wait "$DAEMON_PID" 2>/dev/null || true
DAEMON_PID=""
[[ ! -e "$SOCK" ]] || fail "socket left behind"
cat "$TMP/daemon.err"
echo "APPS OK"
