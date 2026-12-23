#!/usr/bin/env bash
# smoke_s2.sh — S2: broadcast fanout, search over scrollback/screen,
# recipes (`taddctl up`), cold restart with .screens.json sidecar,
# undo close (`taddctl undelete`) and error paths.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TADD="$ROOT/target/debug/tadd"
CTL="$ROOT/target/debug/taddctl"

if [[ ! -x "$TADD" || ! -x "$CTL" ]]; then
  echo "smoke_s2: build first: cargo build -p tadd -p taddctl" >&2
  exit 1
fi

cd "$ROOT"
TMP="$(mktemp -d /tmp/tadd-s2.XXXXXX)"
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
  echo "SMOKE_S2 FAIL: $*" >&2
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
  sleep 0.25
}

stop_daemon() {
  kill "$DAEMON_PID" 2>/dev/null || true
  for _ in $(seq 1 100); do kill -0 "$DAEMON_PID" 2>/dev/null || break; sleep 0.05; done
  if kill -0 "$DAEMON_PID" 2>/dev/null; then fail "daemon did not exit on SIGTERM"; fi
  wait "$DAEMON_PID" 2>/dev/null || true
  DAEMON_PID=""
}

echo "[0] start daemon (--state $STATE)"
start_daemon

echo "[1] broadcast: set 1,2 -> input in 1 reaches 2; clear -> no fanout"
P1="$(ctl pane-new --near 0 --dir right)"
P2="$(ctl split --near 0 --dir down)"
[[ "$P1" == "1" && "$P2" == "2" ]] || fail "pane ids wrong: $P1 $P2"
BT="$(world | jq -r '.panes | length')"
[[ "$BT" == "3" ]] || fail "expected 3 panes, got $BT"
ctl broadcast set --panes 1,2 >/dev/null
[[ "$(world | jq -r '.broadcast | join(",")')" == "1,2" ]] || fail "broadcast not stored"
ctl send-line --pane 1 'echo BR-$((6+36))'
ctl wait --pane 2 --contains BR-42 --timeout 5000 >/dev/null || fail "pane 2 did not get BR-42 via broadcast"
ctl wait --pane 1 --contains BR-42 --timeout 5000 >/dev/null || fail "pane 1 did not get BR-42"
echo "pane 1 -> BR-42; pane 2 -> BR-42 (broadcast)"
if ctl snapshot --pane 0 | grep -q 'BR-42'; then
  fail "pane 0 (not in broadcast) received BR-42"
fi
echo "pane 0 has no BR-42 (outside broadcast)"
ctl broadcast clear >/dev/null
[[ -z "$(world | jq -r '.broadcast | join(",")')" ]] || fail "broadcast clear failed"
ctl send-line --pane 1 'echo BR2-$((1+41))'
ctl wait --pane 1 --contains BR2-42 --timeout 5000 >/dev/null || fail "pane 1 did not get BR2-42"
if ctl wait --pane 2 --contains BR2-42 --timeout 500 >/dev/null 2>&1; then
  fail "pane 2 got input after broadcast clear"
fi
echo "after clear: pane 1 has BR2-42, pane 2 does not"
if ctl broadcast set --panes 1,99 >/dev/null 2>&1; then
  fail "broadcast with unknown pane id succeeded"
fi

echo "[2] search: scrollback, screen, pane filter, limit, total, empty query"
# clear first (it emits ESC[3J which wipes scrollback), then 60 lines scroll into it.
ctl send-line --pane 0 'clear; for i in $(seq 1 60); do echo SB-$i; done'
ctl wait --pane 0 --contains SB-60 --timeout 6000 >/dev/null || fail "pane 0 did not print SB-60"
SEARCH_OUT="$(ctl search SB-37)"
echo "$SEARCH_OUT"
echo "$SEARCH_OUT" | grep -Eq '^pane 0 line [0-9]+ scrollback SB-37$' \
  || fail "search SB-37 did not report a scrollback match"
echo "$SEARCH_OUT" | grep -Eq '^matches: [0-9]+ \(total [0-9]+\)$' \
  || fail "search summary line wrong"
SEARCH_JSON="$(ctl search sb-37 --json)"
echo "$SEARCH_JSON" | jq -e '.total >= 1 and (.matches | length) >= 1
    and (.matches[0] | has("pane") and has("line") and has("scrollback") and has("text"))' >/dev/null \
  || fail "search --json invalid: $SEARCH_JSON"
LIM_OUT="$(ctl search SB- --limit 2)"
echo "$LIM_OUT" | grep -Eq '^matches: 2 \(total [0-9]+\)$' || fail "search --limit 2 wrong: $LIM_OUT"
LIM_TOTAL="$(echo "$LIM_OUT" | sed -n 's/^matches: 2 (total \([0-9]*\))$/\1/p')"
[[ "$LIM_TOTAL" -gt 2 ]] || fail "search total not > limit: $LIM_OUT"
ZERO_OUT="$(ctl search ZZ-NOPE)"
echo "$ZERO_OUT" | grep -q '^matches: 0 (total 0)$' || fail "search ZZ-NOPE not zero: $ZERO_OUT"
if ctl search "" >/dev/null 2>&1; then
  fail "search with empty query succeeded"
fi
if ctl --session t1 search SB-37 --pane 0 >/dev/null 2>&1; then
  fail "search on unknown session succeeded"
fi
echo "search OK: scrollback hit, --json, --limit 2 (total $LIM_TOTAL), zero hits, empty query rejected"

echo "[3] recipe: taddctl up recipes/dev.toml"
UP_OUT="$(ctl up recipes/dev.toml)"
echo "$UP_OUT"
W="$(world)"
echo "$W" | jq -c '{session, panes: [.panes[] | {id, x, y, cols, rows, alive, title}], focus, camera, broadcast}'
[[ "$(echo "$W" | jq -r '.panes | length')" == "2" ]] || fail "recipe did not build 2 panes"
[[ "$(echo "$W" | jq -r '.panes[] | select(.id==0) | "\(.x),\(.y),\(.cols),\(.rows),\(.alive)"')" == "0,0,90,24,true" ]] \
  || fail "recipe pane 0 geometry wrong"
[[ "$(echo "$W" | jq -r '.panes[] | select(.id==1) | "\(.x),\(.y),\(.cols),\(.rows),\(.alive)"')" == "91,0,70,24,true" ]] \
  || fail "recipe pane 1 geometry wrong"
[[ "$(echo "$W" | jq -r '.focus')" == "0" ]] || fail "recipe focus is not 0"
[[ "$(echo "$W" | jq -r '.camera.x')" == "-0.5" ]] || fail "recipe camera not applied"
ctl wait --pane 0 --contains Cargo.toml --timeout 8000 >/dev/null || fail "recipe pane 0 command 'ls' did not run"
ctl wait --pane 1 --contains 'PID USER' --timeout 8000 >/dev/null || fail "recipe pane 1 command 'htop' did not run"
echo "recipe dev.toml: panes on (0,0,90x24) and (91,0,70x24); ls and htop ran"
if ctl up /nonexistent/nope.toml >/dev/null 2>&1; then
  fail "up nonexistent recipe succeeded"
fi
BADTOML="$TMP/bad.toml"
printf 'name = "empty"\n' > "$BADTOML"
if ctl up "$BADTOML" >/dev/null 2>&1; then
  fail "up recipe without [[panes]] succeeded"
fi
printf 'name = "broken\n[[panes]\n' > "$BADTOML"
if ctl up "$BADTOML" >/dev/null 2>&1; then
  fail "up broken TOML succeeded"
fi
echo "up errors: missing file / no [[panes]] / broken TOML -> exit 1"

echo "[4] cold restart with scrollback: marker, SIGTERM, restart same state"
ctl send-line --pane 0 "sh -c 'for i in \$(seq 1 40); do echo PS-\$i; done; echo PERSIST-\$((6*7))-MARK; for i in \$(seq 1 30); do echo PT-\$i; done'"
ctl wait --pane 0 --contains PT-30 --timeout 8000 >/dev/null || fail "persist marker prep failed"
stop_daemon
[[ -f "$STATE.screens.json" ]] || fail "sidecar $STATE.screens.json missing after SIGTERM"
jq -e '.version == 1
       and (.screens.main["0"].lines | any(test("PERSIST-42-MARK")))
       and (.screens.main["0"].scrollback_lines > 0)
       and ((.screens.main["0"].lines | length) <= 2000)' "$STATE.screens.json" >/dev/null \
  || fail "screens sidecar content wrong"
echo "sidecar: $(jq -c '{version, session: (.screens | keys), panes: (.screens.main | keys), lines: (.screens.main["0"].lines | length), scrollback_lines: .screens.main["0"].scrollback_lines}' "$STATE.screens.json")"
start_daemon
SB_OUT="$(ctl snapshot --pane 0 --scrollback)"
echo "$SB_OUT" | grep -q 'PERSIST-42-MARK' || fail "restored screenshot lost PERSIST-42-MARK"
echo "$SB_OUT" | grep -q 'PT-30' || fail "restored screenshot lost PT-30"
SEARCH_RESTART="$(ctl search PERSIST-42-MARK)"
echo "$SEARCH_RESTART"
echo "$SEARCH_RESTART" | grep -q 'PERSIST-42-MARK' || fail "search after restart missed marker"
echo "cold restart: restored scrollback has PERSIST-42-MARK + PT-30; search finds it"

echo "[5] undelete: close pane 0 -> undelete -> same id/geometry, old screen, live shell"
OLD_GEOM="$(world | jq -r '.panes[] | select(.id==0) | "\(.x) \(.y) \(.cols) \(.rows)"')"
ctl pane-close --pane 0 >/dev/null
[[ "$(world | jq -r '[.panes[].id] | join(",")')" == "1" ]] || fail "pane 0 still present after close"
UD_OUT="$(ctl undelete)"
echo "$UD_OUT"
[[ "$UD_OUT" == "pane 0 $OLD_GEOM" ]] || fail "undelete output '$UD_OUT' != 'pane 0 $OLD_GEOM'"
W="$(world)"
echo "$W" | jq -c '.panes[] | {id, x, y, cols, rows, alive, exit_code, attention}'
[[ "$(echo "$W" | jq -r '.panes[] | select(.id==0) | "\(.x),\(.y),\(.cols),\(.rows),\(.alive)"')" == "$(echo "$OLD_GEOM" | tr ' ' ','),true" ]] \
  || fail "undelete geometry/alive wrong"
UD_SB="$(ctl snapshot --pane 0 --scrollback)"
echo "$UD_SB" | grep -q 'PERSIST-42-MARK' || fail "undelete lost old marker"
ctl send-line --pane 0 'echo UND-42'
ctl wait --pane 0 --contains UND-42 --timeout 5000 >/dev/null || fail "undeleted pane does not respond to input"
echo "undelete: pane 0 restored with old geometry/screen, responds to input (UND-42)"

echo "[6] errors: unknown pane/session/method -> ok:false, daemon alive"
if ctl --session nope world >/dev/null 2>&1; then fail "world on unknown session succeeded"; fi
if ctl snapshot --pane 999 >/dev/null 2>&1; then fail "snapshot on unknown pane succeeded"; fi
if ctl search BR-42 --pane 999 >/dev/null 2>&1; then fail "search on unknown pane succeeded"; fi
if ctl send-line --pane 999 x >/dev/null 2>&1; then fail "input to unknown pane succeeded"; fi
BAD_METHOD="$(python3 -c 'import socket,sys; s=socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); s.sendall((sys.argv[2]+"\n").encode()); print(s.recv(65536).decode().strip().splitlines()[-1])' \
  "$SOCK" '{"id":7,"method":"no.such.method","params":{}}')"
echo "$BAD_METHOD" | jq -e '.ok == false' >/dev/null || fail "unknown method not ok:false: $BAD_METHOD"
ctl ping | grep -q pong || fail "daemon died after error requests"
echo "errors are ok:false; daemon still answers ping"

echo "[7] stop daemon via SIGTERM"
stop_daemon
[[ ! -e "$SOCK" ]] || fail "socket file left behind"
cat "$TMP/daemon.err"

echo "SMOKE_S2 OK"
