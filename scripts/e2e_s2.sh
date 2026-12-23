#!/usr/bin/env bash
# E2E S2: scroll view, search overlay + jump, broadcast sync, bookmarks, undelete
# Runs a live tadterm window on DISPLAY=:0 against a real tadd daemon.
set -uo pipefail
cd "$(dirname "$0")/.."
TMP=$(mktemp -d /tmp/tadd-e2e-s2.XXXXXX)
export TADD_SOCK=$TMP/tadd.sock
export TADD_STATE=$TMP/world.json
DAD_PID=""
WIN_PID=""
cleanup() {
  [ -n "$WIN_PID" ] && kill "$WIN_PID" 2>/dev/null
  [ -n "$DAD_PID" ] && kill "$DAD_PID" 2>/dev/null
  wait 2>/dev/null
  rm -rf "$TMP"
}
trap cleanup EXIT
fail() { echo "E2E-S2 FAIL: $1"; exit 1; }
ctl() { target/debug/taddctl "$@"; }
wjson() { ctl world --json; }
focus_win() {
  local w=$1
  for i in $(seq 1 20); do
    DISPLAY=:0 xdotool windowactivate --sync "$w" 2>/dev/null
    DISPLAY=:0 xdotool windowfocus "$w" 2>/dev/null
    sleep 0.15
    [ "$(DISPLAY=:0 xdotool getwindowfocus 2>/dev/null)" = "$w" ] && return 0
  done
  return 1
}
win_focused() { [ "$(DISPLAY=:0 xdotool getwindowfocus 2>/dev/null)" = "$WIN" ]; }
send_key() { focus_win "$WIN" >/dev/null 2>&1 || true; DISPLAY=:0 xdotool key --delay 90 "$@"; }
prefix_key() { send_key ctrl+b; sleep 0.25; send_key "$1"; sleep 0.55; }
type_text() { focus_win "$WIN" >/dev/null 2>&1 || true; win_focused && DISPLAY=:0 xdotool type --delay 35 -- "$1"; }

echo "[1] daemon + 2-pane cluster, scrollback in pane 0"
target/debug/tadd --shell /bin/fish --cols 70 --rows 16 --state "$TADD_STATE" >"$TMP/tadd.log" 2>&1 &
DAD_PID=$!
for i in $(seq 1 50); do [ -S "$TADD_SOCK" ] && break; sleep 0.1; done
[ -S "$TADD_SOCK" ] || fail "no socket"
ctl pane-new --x 72 --y 0 --cols 60 --rows 16 --shell /bin/fish >/dev/null
ctl send-line --pane 0 'clear; for i in (seq 1 40); echo SB-$i; end' >/dev/null
ctl wait --pane 0 --contains "SB-40" --timeout 5000 >/dev/null || fail "scrollback content"
ctl wait --pane 0 --idle 300 --timeout 2000 >/dev/null || true
ctl focus --pane 0 >/dev/null
sleep 0.4
echo "world:"; ctl world | head -4

echo "[2] live window (calm)"
DISPLAY=:0 target/debug/tadterm --theme calm >"$TMP/win.log" 2>&1 &
WIN_PID=$!
for i in $(seq 1 60); do WIN=$(DISPLAY=:0 xdotool search --name 'tadterm' 2>/dev/null | head -1); [ -n "$WIN" ] && break; sleep 0.1; done
[ -n "$WIN" ] || fail "window not found"
sleep 1.5
focus_win "$WIN" || fail "cannot focus window"
echo "window $WIN, x11 focus $(DISPLAY=:0 xdotool getwindowfocus)"

echo "[3] scroll view: Ctrl+B [ ; g (top) ; unbound key must not reach pty ; q"
BEFORE=$(ctl snapshot --pane 0 | md5sum | cut -d' ' -f1)
prefix_key bracketleft
sleep 0.6
send_key g
sleep 0.5
DISPLAY=:0 import -window "$WIN" shots/s2-scroll-top.png || fail "import scroll top"
send_key z
sleep 0.3
send_key q
sleep 0.5
AFTER=$(ctl snapshot --pane 0 | md5sum | cut -d' ' -f1)
echo "pane 0 unchanged by scroll view keys: $([ "$BEFORE" = "$AFTER" ] && echo yes || echo NO)"
[ "$BEFORE" = "$AFTER" ] || fail "scroll view leaked keys to pty"
send_key q >/dev/null 2>&1 || true
[ -s shots/s2-scroll-top.png ] || fail "no scroll screenshot"
ls -l shots/s2-scroll-top.png

echo "[4] search overlay: Ctrl+B / ; type SB-37 ; Enter ; screenshot ; Enter (jump) ; q"
prefix_key slash
sleep 0.4
type_text 'SB-37'
sleep 0.2
send_key Return
sleep 0.9
DISPLAY=:0 import -window "$WIN" shots/s2-search.png || fail "import search"
ls -l shots/s2-search.png
send_key Return
sleep 0.8
DISPLAY=:0 import -window "$WIN" shots/s2-search-jump.png || fail "import jump"
ls -l shots/s2-search-jump.png
send_key q
sleep 0.4

echo "[5] broadcast sync: Ctrl+B s toggles the cluster; typed command hits both panes"
ctl focus --pane 0 >/dev/null
sleep 0.4
BC=""
for i in 1 2 3; do
  prefix_key s
  sleep 0.5
  BC=$(wjson | python3 -c 'import json,sys; print(",".join(str(x) for x in sorted(json.load(sys.stdin).get("broadcast",[]))))')
  [ -n "$BC" ] && break
done
echo "broadcast: [$BC]"
[ "$BC" = "0,1" ] || fail "broadcast should be 0,1, got [$BC]"
# type in focused pane 0 -> daemon fans out to pane 1 as well
TYPED=0
for attempt in 1 2 3; do
  type_text 'echo BR-(math 6 + 36)'
  send_key Return
  if ctl wait --pane 0 --contains BR-42 --timeout 2500 >/dev/null; then TYPED=1; break; fi
  ctl send --pane 0 $'\x15' >/dev/null 2>&1 || true
  sleep 0.2
done
if [ "$TYPED" != "1" ]; then
  echo "--- pane 0:"; ctl snapshot --pane 0 | tail -8
  echo "--- pane 1:"; ctl snapshot --pane 1 | tail -8
  echo "--- focus: $(wjson | python3 -c 'import json,sys; print(json.load(sys.stdin)["focus"])')"
  echo "--- win.log:"; cat "$TMP/win.log"
  fail "BR-42 not in pane 0"
fi
ctl wait --pane 1 --contains BR-42 --timeout 5000 >/dev/null || fail "BR-42 not in pane 1 (no fanout)"
echo "fanout OK: BR-42 in both panes"
prefix_key s
sleep 0.6
BC2=$(wjson | python3 -c 'import json,sys; print(json.load(sys.stdin).get("broadcast",[]))')
echo "broadcast after toggle off: $BC2"
[ "$BC2" = "[]" ] || fail "broadcast should be cleared, got $BC2"

echo "[6] bookmarks: Ctrl+B b saves camera; change camera; Ctrl+B B returns"
prefix_key b
sleep 0.6
BM=$(wjson | python3 -c 'import json,sys; w=json.load(sys.stdin); print(json.dumps(w["bookmarks"][-1]) if w["bookmarks"] else "")')
echo "bookmark: $BM"
[ -n "$BM" ] || fail "no bookmark added"
ctl camera --x 12 --y 7 --zoom 1.25 >/dev/null
sleep 0.8
CAMC=$(wjson | python3 -c 'import json,sys; c=json.load(sys.stdin)["camera"]; print(round(c["x"],2), round(c["y"],2), round(c["zoom"],2))')
echo "camera moved via ctl: $CAMC"
prefix_key B
sleep 0.9
python3 - "$BM" <<'EOF' || exit 1
import json, subprocess, sys, os
bm = json.loads(sys.argv[1])
out = subprocess.check_output(["target/debug/taddctl", "world", "--json"], text=True)
cam = json.loads(out)["camera"]
ok = abs(cam["x"]-bm["x"]) < 0.01 and abs(cam["y"]-bm["y"]) < 0.01 and abs(cam["zoom"]-bm["zoom"]) < 0.01
print("camera after B:", cam, "bookmark:", bm, "->", "OK" if ok else "MISMATCH")
sys.exit(0 if ok else 1)
EOF
[ $? -eq 0 ] || fail "bookmark jump failed"

echo "[7] undelete: Ctrl+B x closes focused pane 0; Ctrl+B u restores it"
prefix_key x
sleep 0.8
N1=$(wjson | python3 -c 'import json,sys; w=json.load(sys.stdin); print(len(w["panes"]), "0" in [str(p["id"]) for p in w["panes"]])')
echo "after close: panes/pane0exists = $N1"
[ "${N1%% *}" = "1" ] || fail "pane 0 was not closed"
prefix_key u
sleep 1.0
N2=$(wjson | python3 -c 'import json,sys; w=json.load(sys.stdin); ids=sorted(p["id"] for p in w["panes"]); p0=[p for p in w["panes"] if p["id"]==0]; print(len(ids), ids, p0[0]["alive"] if p0 else None)')
echo "after undelete: $N2"
[ "${N2%% *}" = "2" ] || fail "undelete did not restore the pane"
DISPLAY=:0 import -window "$WIN" shots/s2-after-undelete.png || fail "import undelete"
ls -l shots/s2-after-undelete.png

echo "[8] stderr check"
if [ -s "$TMP/win.log" ]; then echo "--- win.log:"; cat "$TMP/win.log"; fi
echo "E2E_S2 OK"
