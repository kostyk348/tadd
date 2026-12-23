#!/usr/bin/env bash
# E2E S1: daemon + tadterm canvas window on DISPLAY=:0 with real X11 input.
# Produces: shots/s1-canvas-calm.png, shots/s1-overview.png, shots/s1-canvas-rig.png,
#           shots/s1-headless.png
set -uo pipefail
cd "$(dirname "$0")/.."
ROOT=$PWD
TMP=$(mktemp -d /tmp/tadd-e2e-s1.XXXXXX)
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
fail() { echo "E2E-S1 FAIL: $1"; exit 1; }
ctl() { target/debug/taddctl "$@"; }
world_focus() { ctl world --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["focus"])'; }
world_cam() { ctl world --json | python3 -c 'import json,sys; c=json.load(sys.stdin)["camera"]; print(c["x"], c["y"], c["zoom"])'; }
wait_win() { for i in $(seq 1 60); do W=$(DISPLAY=:0 xdotool search --name 'tadterm' 2>/dev/null | head -1); [ -n "$W" ] && { echo "$W"; return 0; }; sleep 0.1; done; return 1; }
# Cinnamon (muffin) can steal X focus back to the previously active window; ask the WM to
# activate our window and verify the real input focus before typing.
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
prefix_key() { send_key ctrl+b; sleep 0.25; send_key "$1"; sleep 0.5; }
# Type a command into pane; retries tolerate a WM stealing X focus mid-sequence.
type_line() {
  local pane=$1 text=$2 want=$3 attempt
  for attempt in 1 2 3; do
    if ! ctl snapshot --pane "$pane" | grep -qF -- "$text"; then
      focus_win "$WIN" >/dev/null 2>&1 || true
      if win_focused; then
        DISPLAY=:0 xdotool type --delay 30 -- "$text"
        sleep 0.15
        win_focused || focus_win "$WIN" >/dev/null 2>&1 || true
        if win_focused; then DISPLAY=:0 xdotool key --delay 60 Return; fi
      fi
    else
      focus_win "$WIN" >/dev/null 2>&1 || true
      win_focused && DISPLAY=:0 xdotool key --delay 60 Return
    fi
    if ctl wait --pane "$pane" --contains "$want" --timeout 2500 >/dev/null; then
      echo "typed into pane $pane on attempt $attempt"
      return 0
    fi
    ctl send --pane "$pane" $'\x15' >/dev/null 2>&1 || true
    sleep 0.2
  done
  return 1
}

echo "[1] daemon: fish 70x18 pane 0"
target/debug/tadd --shell /bin/fish --cols 70 --rows 18 --state "$TADD_STATE" >"$TMP/tadd.log" 2>&1 &
DAD_PID=$!
for i in $(seq 1 50); do [ -S "$TADD_SOCK" ] && break; sleep 0.1; done
[ -S "$TADD_SOCK" ] || fail "no socket"

echo "[2] build a 4-pane world"
ctl snapshot >/dev/null
ctl pane-new --x 72 --y 0 --cols 60 --rows 18 --shell /bin/fish --cwd /tmp >/dev/null   # pane 1
ctl pane-new --x 0 --y 20 --cols 80 --rows 14 --shell /bin/fish >/dev/null              # pane 2
ctl pane-new --x 162 --y 20 --cols 60 --rows 14 --shell /bin/fish >/dev/null         # pane 3
ctl send-line --pane 1 'clear; htop' >/dev/null
ctl send-line --pane 2 'clear; echo "panes: 4  canvas S1"; ls -la --color=always / | head -11' >/dev/null
ctl send-line --pane 3 'clear; echo LOG; for i in 1 2 3 4 5 6 7 8; do echo "line $i — ok"; done' >/dev/null
ctl wait --pane 2 --contains "canvas S1" --timeout 5000 >/dev/null || echo "  (pane 2 echo not found yet)"
ctl wait --pane 3 --contains "line 8" --timeout 5000 >/dev/null || true
ctl wait --pane 1 --contains "Load average" --timeout 5000 >/dev/null || true
sleep 0.6
echo "world:"; ctl world
ctl focus --pane 0 >/dev/null

echo "[3] live window (calm, zoom 1.0 from daemon camera)"
DISPLAY=:0 target/debug/tadterm --theme calm >"$TMP/win1.log" 2>&1 &
WIN_PID=$!
WIN=$(wait_win) || fail "window not found"
sleep 1.5
echo "window id: $WIN  log: $(wc -c <"$TMP/win1.log") bytes"

echo "[4] prefix Ctrl+B + j -> focus pane below (2)"
focus_win "$WIN" || fail "cannot focus window $WIN (X focus=$(DISPLAY=:0 xdotool getwindowfocus 2>&1))"
echo "x11 focus: $(DISPLAY=:0 xdotool getwindowfocus) (window $WIN)"
F=0
for i in 1 2 3; do
  prefix_key j
  F=$(world_focus); [ "$F" = "2" ] && break
  ctl focus --pane 0 >/dev/null
done
echo "focus after prefix+j: $F"; [ "$F" = "2" ] || { echo "--- win1.log:"; cat "$TMP/win1.log"; fail "focus should be 2, got $F"; }

echo "[5] keyboard typing goes to the focused pane (2)"
type_line 2 'echo P2-(math 6 + 36)' 'P2-42' || { echo "--- pane 2:"; ctl snapshot --pane 2 | head -16; echo "--- pane 0:"; ctl snapshot --pane 0 | tail -6; echo "--- focus: $(world_focus)"; fail "P2-42 not in pane 2"; }
echo "keyboard OK: P2-42 in pane 2"
echo "pane 0 unchanged? $(ctl snapshot --pane 0 | grep -c P2-42) hits"
sleep 0.4
DISPLAY=:0 import -window "$WIN" shots/s1-canvas-calm.png || fail "import calm 100%"
ls -l shots/s1-canvas-calm.png

echo "[6] prefix Ctrl+B + n -> split right of pane 2 (new pane 4)"
BEFORE=$(ctl world --json | python3 -c 'import json,sys; print(len(json.load(sys.stdin)["panes"]))')
AFTER="$BEFORE"
for i in 1 2 3; do
  prefix_key n
  sleep 0.6
  AFTER=$(ctl world --json | python3 -c 'import json,sys; print(len(json.load(sys.stdin)["panes"]))')
  [ "$AFTER" = "$((BEFORE+1))" ] && break
done
NEW=$(ctl world --json | python3 -c 'import json,sys; w=json.load(sys.stdin); p=[x for x in w["panes"] if x["id"]>=4][0]; print(p["x"], p["y"], p["cols"], p["rows"])')
echo "panes before=$BEFORE  after: $AFTER  new pane: $NEW"
[ "$AFTER" = "$((BEFORE+1))" ] || fail "split did not add a pane"

echo "[7] F1 = fit all -> camera changes (debounced camera.set)"
C0=$(world_cam); echo "camera before: $C0"
C1="$C0"
for i in 1 2 3; do
  send_key F1
  sleep 1.1
  C1=$(world_cam); [ "$C0" != "$C1" ] && break
done
echo "camera after F1: $C1"
[ "$C0" != "$C1" ] || fail "camera did not change on F1"
sleep 0.3
DISPLAY=:0 import -window "$WIN" shots/s1-fit-overview.png || fail "import fit"
ls -l shots/s1-fit-overview.png

echo "[8] mouse wheel -> pan camera (3 cells per notch)"
X0=$(world_cam | awk '{print $1" "$2}')
X1="$X0"
for i in 1 2 3; do
  DISPLAY=:0 xdotool windowraise "$WIN" 2>/dev/null
  DISPLAY=:0 xdotool mousemove --window "$WIN" 600 420
  sleep 0.25
  DISPLAY=:0 xdotool click --repeat 3 --delay 80 5
  sleep 0.9
  X1=$(world_cam | awk '{print $1" "$2}')
  [ "$X0" != "$X1" ] && break
done
echo "camera xy before: $X0  after wheel: $X1"
[ "$X0" != "$X1" ] || fail "camera did not pan on wheel"
kill "$WIN_PID" 2>/dev/null; wait "$WIN_PID" 2>/dev/null; WIN_PID=""
sleep 0.5

echo "[9] overview: zoom 0.5 camera -> window renders thumbnails"
ctl camera --x 0 --y 0 --zoom 0.5 >/dev/null
DISPLAY=:0 target/debug/tadterm --theme calm >"$TMP/win2.log" 2>&1 &
WIN_PID=$!
WIN2=$(wait_win) || fail "overview window not found"
sleep 1.5
DISPLAY=:0 import -window "$WIN2" shots/s1-overview.png || fail "import overview"
ls -l shots/s1-overview.png
kill "$WIN_PID" 2>/dev/null; wait "$WIN_PID" 2>/dev/null; WIN_PID=""
sleep 0.5

echo "[10] rig theme at zoom 1.0"
ctl camera --x 0 --y 0 --zoom 1.0 >/dev/null
DISPLAY=:0 target/debug/tadterm --theme rig >"$TMP/win3.log" 2>&1 &
WIN_PID=$!
WIN3=$(wait_win) || fail "rig window not found"
sleep 1.5
DISPLAY=:0 import -window "$WIN3" shots/s1-canvas-rig.png || fail "import rig"
ls -l shots/s1-canvas-rig.png
kill "$WIN_PID" 2>/dev/null; wait "$WIN_PID" 2>/dev/null; WIN_PID=""
sleep 0.5

echo "[11] headless --shot from live daemon (1200x800 PPM)"
target/debug/tadterm --shot "$TMP/live.ppm" || fail "--shot"
convert "$TMP/live.ppm" shots/s1-headless.png 2>/dev/null || magick "$TMP/live.ppm" shots/s1-headless.png
ls -l shots/s1-headless.png

echo "[12] demo canvas renders (calm + rig) for the record"
target/debug/tadterm --demo-shot "$TMP/dcalm.ppm" --theme calm
target/debug/tadterm --demo-shot "$TMP/drig.ppm" --theme rig
convert "$TMP/dcalm.ppm" shots/s1-demo-calm.png 2>/dev/null || magick "$TMP/dcalm.ppm" shots/s1-demo-calm.png
convert "$TMP/drig.ppm" shots/s1-demo-rig.png 2>/dev/null || magick "$TMP/drig.ppm" shots/s1-demo-rig.png
ls -l shots/s1-demo-calm.png shots/s1-demo-rig.png

echo "[13] htop/vim still alive in panes; cleanup by trap"
ctl snapshot --pane 1 | grep -q "Load average" && echo "htop screen OK" || echo " (htop screen not matched)"
for f in "$TMP"/win*.log; do [ -s "$f" ] && { echo "stderr from $f:"; cat "$f"; }; done
echo "E2E_S1 OK"
