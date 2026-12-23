#!/usr/bin/env bash
# smoke_s1.sh — S1 world of panes: pane-new/split geometry, resize (stty size),
# attention via BEL + focus reset, exit code, move, camera, bookmarks, stats,
# and persistence across a daemon restart (SIGTERM → same --state/--socket).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TADD="$ROOT/target/debug/tadd"
CTL="$ROOT/target/debug/taddctl"

if [[ ! -x "$TADD" || ! -x "$CTL" ]]; then
  echo "smoke_s1: build first: cargo build -p tadd -p taddctl" >&2
  exit 1
fi

TMP="$(mktemp -d /tmp/tadd-s1.XXXXXX)"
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
world() { ctl --json world; }

fail() {
  echo "SMOKE_S1 FAIL: $*" >&2
  echo "--- daemon stderr ---" >&2
  cat "$TMP/daemon.err" >&2 2>/dev/null || true
  echo "--- world ---" >&2
  "$CTL" --sock "$SOCK" --json world >&2 2>/dev/null || true
  exit 1
}

start_daemon() {
  "$TADD" --socket "$SOCK" --state "$STATE" --shell /bin/sh --cols 80 --rows 24 \
    >"$TMP/daemon.out" 2>>"$TMP/daemon.err" &
  DAEMON_PID=$!
  for _ in $(seq 1 100); do [[ -S "$SOCK" ]] && break; sleep 0.05; done
  [[ -S "$SOCK" ]] || fail "socket $SOCK did not appear"
  sleep 0.2
}

stop_daemon() {
  kill "$DAEMON_PID" 2>/dev/null || true
  for _ in $(seq 1 100); do kill -0 "$DAEMON_PID" 2>/dev/null || break; sleep 0.05; done
  if kill -0 "$DAEMON_PID" 2>/dev/null; then fail "daemon did not exit on SIGTERM"; fi
  wait "$DAEMON_PID" 2>/dev/null || true
  DAEMON_PID=""
}

echo "[1] start daemon (--state $STATE)"
start_daemon
W="$(world)"
echo "$W" | jq -c '{session, panes: [.panes[] | {id, x, y, cols, rows, alive}], camera, focus}'
[[ "$(echo "$W" | jq -r '.panes | length')" == "1" ]] || fail "expected 1 pane in fresh world"
[[ "$(echo "$W" | jq -r '.panes[0].cols')" == "80" ]] || fail "pane 0 is not 80 cols"
[[ "$(echo "$W" | jq -r '.focus')" == "0" ]] || fail "pane 0 is not focused"

echo "[2] pane-new near pane 0 (right), split down, split right, auto placement"
P1="$(ctl pane-new --near 0 --dir right)"
[[ "$P1" == "1" ]] || fail "pane-new --near 0 --dir right returned '$P1'"
P2="$(ctl split --near 0 --dir down)"
[[ "$P2" == "2" ]] || fail "split --near 0 --dir down returned '$P2'"
P3="$(ctl split --near 1 --dir right)"
[[ "$P3" == "3" ]] || fail "split --near 1 --dir right returned '$P3'"
P4="$(ctl pane-new)"
W="$(world)"
echo "$W" | jq -c '.panes[] | {id, x, y, cols, rows, alive}'
# right of pane 0: x = 0 + 80 + 1 = 81, y = 0, same size as pane 0
[[ "$(echo "$W" | jq -r '.panes[] | select(.id==1) | "\(.x),\(.y),\(.cols),\(.rows)"')" == "81,0,80,24" ]] \
  || fail "split right geometry wrong"
# down from pane 0: x = 0, y = 0 + 24 + 1 = 25
[[ "$(echo "$W" | jq -r '.panes[] | select(.id==2) | "\(.x),\(.y),\(.cols),\(.rows)"')" == "0,25,80,24" ]] \
  || fail "split down geometry wrong"
# right of pane 1 (x 81..161): x = 81 + 80 + 1 = 162, y = 0
[[ "$(echo "$W" | jq -r '.panes[] | select(.id==3) | "\(.x),\(.y),\(.cols),\(.rows)"')" == "162,0,80,24" ]] \
  || fail "split right of pane 1 geometry wrong"
# auto placement: right of the rightmost pane (162+80+1 = 243), y = 0
[[ "$(echo "$W" | jq -r --argjson id "$P4" '.panes[] | select(.id==$id) | "\(.x),\(.y),\(.cols),\(.rows)"')" == "243,0,80,24" ]] \
  || fail "auto pane placement wrong (pane $P4)"
# new pane is focused by default
[[ "$(echo "$W" | jq -r '.focus')" == "$P4" ]] || fail "new pane $P4 is not focused"
# session.list reports the pane count
ctl list | grep -q 'panes=5' || fail "session.list does not report panes=5: $(ctl list)"
AUTO_FOCUS="$(echo "$W" | jq -r '.focus')"
echo "panes: 0..$P4, focus=$AUTO_FOCUS, splits adjacent with 1-cell gap"

echo "[3] pane-move and pane-resize; stty size inside the resized pane"
ctl pane-move --pane 1 --x 300 --y 100 >/dev/null
[[ "$(world | jq -r '.panes[] | select(.id==1) | "\(.x),\(.y),\(.cols),\(.rows)"')" == "300,100,80,24" ]] \
  || fail "pane-move did not only move pane 1"
ctl pane-resize --pane 1 --cols 40 --rows 10 >/dev/null
[[ "$(world | jq -r '.panes[] | select(.id==1) | "\(.x),\(.y),\(.cols),\(.rows)"')" == "300,100,40,10" ]] \
  || fail "pane-resize did not apply 40x10"
ctl send-line --pane 1 'stty size'
STTY_OUT="$(ctl wait --pane 1 --contains '10 40' --timeout 5000)" || fail "stty size in pane 1 did not report '10 40'"
echo "$STTY_OUT" | grep -q '10 40' || fail "stty size output missing '10 40'"
echo "pane 1: stty size -> $(echo "$STTY_OUT" | grep -o '10 40' | head -1)"
# pane-resize with explicit position keeps the geometry in one call
ctl pane-resize --pane 1 --cols 40 --rows 10 --x 300 --y 110 >/dev/null
[[ "$(world | jq -r '.panes[] | select(.id==1) | "\(.x),\(.y),\(.cols),\(.rows)"')" == "300,110,40,10" ]] \
  || fail "pane-resize --x/--y wrong"

echo "[4] BEL raises attention; focus clears it"
ctl send-line --pane 2 "printf '\\a'"
ATT=""
for _ in $(seq 1 80); do
  ATT="$(world | jq -r '.panes[] | select(.id==2) | .attention')"
  [[ "$ATT" == "true" ]] && break
  sleep 0.05
done
[[ "$ATT" == "true" ]] || fail "BEL in pane 2 did not set attention=true"
echo "pane 2: attention=true after BEL"
ctl focus --pane 2 >/dev/null
W="$(world)"
[[ "$(echo "$W" | jq -r '.focus')" == "2" ]] || fail "focus --pane 2 did not set world.focus"
[[ "$(echo "$W" | jq -r '.panes[] | select(.id==2) | .attention')" == "false" ]] \
  || fail "focus did not clear pane 2 attention"
echo "focus pane 2: attention=false"

echo "[5] pane-new --argv '/bin/sh -c exit 7' -> alive=false, exit_code=7"
EID="$(ctl pane-new --argv '/bin/sh -c exit 7' --x 600 --y 0)"
echo "exit pane id: $EID"
DEAD=""
for _ in $(seq 1 80); do
  DEAD="$(world | jq -r --argjson id "$EID" '.panes[] | select(.id==$id) | "\(.alive),\(.exit_code),\(.attention)"')"
  [[ "$DEAD" == "false,7,true" ]] && break
  sleep 0.05
done
[[ "$DEAD" == "false,7,true" ]] || fail "exit pane state wrong: $DEAD (want false,7,true)"
echo "pane $EID: alive=false exit_code=7 attention=true"

echo "[6] camera.set, bookmark add/remove"
ctl camera --x 3.5 --y 1.25 --zoom 1.5 >/dev/null
ctl bookmark add home --x 10 --y 20 --zoom 2 >/dev/null
ctl bookmark add cur >/dev/null   # no coords -> current world camera
W="$(world)"
echo "$W" | jq -c '{camera, focus, bookmarks}'
[[ "$(echo "$W" | jq -r '"\(.camera.x),\(.camera.y),\(.camera.zoom)"')" == "3.5,1.25,1.5" ]] \
  || fail "camera.set wrong"
[[ "$(echo "$W" | jq -r '.bookmarks | length')" == "2" ]] || fail "expected 2 bookmarks"
[[ "$(echo "$W" | jq -r '.bookmarks[] | select(.name=="cur") | "\(.x),\(.y),\(.zoom)"')" == "3.5,1.25,1.5" ]] \
  || fail "bookmark without coords must take the world camera"
ctl bookmark remove cur >/dev/null
W="$(world)"
[[ "$(echo "$W" | jq -r '.bookmarks | length')" == "1" ]] || fail "bookmark remove failed"
[[ "$(echo "$W" | jq -r '.bookmarks[0].name')" == "home" ]] || fail "wrong bookmark left after remove"
echo "camera (3.5,1.25,1.5) and bookmark 'home' set; 'cur' added/removed"

echo "[7] stats: JSON with cpu_pct / mem_used_mb / mem_total_mb"
ST="$(ctl stats --timeout 3000)" || fail "stats command failed"
echo "$ST" | jq -c '{session, cpu_pct, mem_used_mb, mem_total_mb, panes: [.panes[] | {pane, cpu_pct}]}'
echo "$ST" | jq -e '.cpu_pct != null and .mem_used_mb > 0 and .mem_total_mb > 0
                 and (.mem_used_mb <= .mem_total_mb) and (.panes | length) > 0
                 and (.panes | all(has("cpu_pct")))' >/dev/null \
  || fail "stats JSON incomplete: $ST"
[[ "$(echo "$ST" | jq -r '.session')" == "main" ]] || fail "stats session is not main"
echo "stats OK: $(echo "$ST" | jq -r '"\(.panes|length) panes, cpu=\(.cpu_pct)%, mem=\(.mem_used_mb)/\(.mem_total_mb) MB"')"

echo "[7b] per-pane cpu_pct follows a busy process tree"
ctl send-line --pane 1 'yes > /dev/null & echo BUSY-$!'
ctl wait --pane 1 --contains 'BUSY-' --timeout 4000 >/dev/null || fail "could not start a busy loop in pane 1"
sleep 0.8
ST2="$(ctl stats --timeout 3000)" || fail "stats (busy) failed"
BUSY_CPU="$(echo "$ST2" | jq -r '.panes[] | select(.pane==1) | .cpu_pct')"
echo "pane 1 cpu_pct while 'yes' runs: $BUSY_CPU"
awk -v c="$BUSY_CPU" 'BEGIN { exit !(c + 0 > 5) }' || fail "pane 1 cpu_pct stayed at $BUSY_CPU"
WCPU="$(world | jq -r '.panes[] | select(.id==1) | .cpu_pct')"
echo "world pane 1 cpu_pct: $WCPU"
awk -v c="$WCPU" 'BEGIN { exit !(c + 0 > 5) }' || fail "world PaneInfo.cpu_pct not updated ($WCPU)"
ctl send-line --pane 1 'kill $!; echo BUSY-KILLED'
ctl wait --pane 1 --contains 'BUSY-KILLED' --timeout 4000 >/dev/null || fail "could not stop the busy loop"

echo "[8] persistence: SIGTERM -> restart with the same --state/--socket"
BEFORE="$(world | jq -S -c 'del(.panes[].cpu_pct, .panes[].title)')"
ALIVE_BEFORE="$(world | jq -r '[.panes[] | select(.alive) | .id] | sort | join(",")')"
echo "before: ids=$ALIVE_BEFORE camera=$(world | jq -c .camera) focus=$(world | jq -r .focus) bookmarks=$(world | jq -c .bookmarks)"
stop_daemon
[[ ! -e "$SOCK" ]] || fail "socket left behind after SIGTERM"
[[ -f "$STATE" ]] || fail "state file $STATE missing after SIGTERM"
echo "state file on disk: $(jq -c '{version, sessions: (.sessions | keys), main: (.sessions.main | {camera, focus, bookmarks, panes: [.panes[] | {id, x, y, cols, rows, shell, cwd, argv}]})}' "$STATE")"

# Same --state and --socket; --shell/--cols/--rows must be ignored on restore.
start_daemon
AFTER=""
for _ in $(seq 1 100); do
  AFTER="$(world | jq -S -c 'del(.panes[].cpu_pct, .panes[].title)')"
  [[ "$AFTER" == "$BEFORE" ]] && break
  sleep 0.05
done
if [[ "$AFTER" != "$BEFORE" ]]; then
  echo "before: $BEFORE" >&2
  echo "after : $AFTER" >&2
  fail "world changed after restart"
fi
echo "after : ids=$(world | jq -r '[.panes[] | select(.alive) | .id] | sort | join(",")') camera=$(world | jq -c .camera) focus=$(world | jq -r .focus) bookmarks=$(world | jq -c .bookmarks)"
[[ "$(world | jq -r '.panes[] | select(.id==0) | "\(.cols),\(.rows)"')" == "80,24" ]] \
  || fail "restore applied --cols/--rows instead of the persisted 80x24 pane 0"
# restored panes are live shells with their old geometry
ctl send-line --pane 1 'echo S1-RESTORED-$((40+2))'
REST="$(ctl wait --pane 1 --contains 'S1-RESTORED-42' --timeout 5000)" || fail "restored pane 1 is not a live shell"
echo "$REST" | grep -q 'S1-RESTORED-42' || fail "no S1-RESTORED-42 in restored pane 1"
ctl send-line --pane 1 'stty size'
REST2="$(ctl wait --pane 1 --contains '10 40' --timeout 5000)" || fail "restored pane 1 lost its 40x10 geometry"
echo "restored pane 1: live shell, stty size 10 40"

echo "[9] error paths: bad session/pane/method are ok:false, daemon survives"
if ctl --session nope snapshot >/dev/null 2>&1; then fail "snapshot on unknown session succeeded"; fi
if ctl snapshot --pane 999 >/dev/null 2>&1; then fail "snapshot on unknown pane succeeded"; fi
if ctl --session nope world >/dev/null 2>&1; then fail "world.get on unknown session succeeded"; fi
if ctl pane-close --pane 999 >/dev/null 2>&1; then fail "pane-close on unknown pane succeeded"; fi
if ctl bookmark remove nonexistent >/dev/null 2>&1; then fail "bookmark remove of unknown name succeeded"; fi
ctl ping | grep -q pong || fail "daemon died after error requests"
echo "errors are ok:false; daemon still answers ping"

echo "[10] stop daemon via SIGTERM"
stop_daemon
[[ ! -e "$SOCK" ]] || fail "socket file left behind"
cat "$TMP/daemon.err"

echo "SMOKE_S1 OK"
