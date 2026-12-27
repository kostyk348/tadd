#!/usr/bin/env bash
# E2E S7: client mouse reporting to PTY apps (1000/1002/1003 + SGR 1006),
# Alt/Shift-drag local selection override, mouse-mode off restores focus/
# selection/click behaviour, and the e2e_s2..e2e_s6 regressions (one retry each).
#
# Runs a live tadterm window on DISPLAY=:0 against a real tadd daemon (fish).
set -uo pipefail
cd "$(dirname "$0")/.."
ROOT=$PWD
export DISPLAY=:0
TMP=$(mktemp -d /tmp/tadd-e2e-s7.XXXXXX)
export TADD_SOCK=$TMP/tadd.sock
export TADD_STATE=$TMP/world.json
export XDG_CONFIG_HOME=$TMP/xdg
DAD_PID=""
WIN_PID=""
WIN=""
mkdir -p shots
cleanup() {
  [ -n "$WIN_PID" ] && kill "$WIN_PID" 2>/dev/null
  [ -n "$DAD_PID" ] && kill "$DAD_PID" 2>/dev/null
  wait 2>/dev/null
  rm -rf "$TMP"
}
trap cleanup EXIT
fail() { echo "E2E-S7 FAIL: $1"; exit 1; }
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
shot() { DISPLAY=:0 import -window "$WIN" "shots/$1" || fail "import $1"; ls -l "shots/$1"; }
clip_read() { DISPLAY=:0 xclip -selection clipboard -o 2>/dev/null || true; }
# Window-relative mouse helpers (client pixels).
move_px() {
  # --sync can hang when the pointer is already at the target (repeated cell);
  # bound it and treat a timeout as "already there".
  timeout 3 env DISPLAY=:0 xdotool mousemove --sync --window "$WIN" "$1" "$2" || true
  sleep 0.25
}
click_px() {
  move_px "$1" "$2" || return 1
  win_focused || return 1
  DISPLAY=:0 xdotool mousedown 1 || return 1
  sleep 0.12
  DISPLAY=:0 xdotool mouseup 1 || return 1
  sleep 0.35
}
drag_px() {
  move_px "$1" "$2" || return 1
  win_focused || return 1
  DISPLAY=:0 xdotool mousedown 1 || return 1
  sleep 0.15
  timeout 3 env DISPLAY=:0 xdotool mousemove --sync --window "$WIN" "$3" "$4" || true
  sleep 0.25
  DISPLAY=:0 xdotool mouseup 1 || return 1
  sleep 0.35
}
mouse_mode() { # Frame.mouse_mode of pane 0 from JSON snapshot
  ctl --json snapshot --pane 0 2>/dev/null | python3 -c \
    'import json,sys
d=json.load(sys.stdin)
print(d.get("frame", d).get("mouse_mode", -1))' 2>/dev/null || echo -1
}
wait_mouse_mode() { # expected, polls ~6 s
  local want=$1 got
  for _i in $(seq 1 40); do
    got=$(mouse_mode)
    [ "$got" = "$want" ] && return 0
    sleep 0.15
  done
  echo "mouse_mode=$got (wanted $want)"
  return 1
}
# Crop hash (ImageMagick raw RGB) for region-exact screenshot comparisons.
crop_hash() { convert "shots/$1" -crop "$2" +repage rgb:- 2>/dev/null | md5sum | cut -d' ' -f1; }

which xclip >/dev/null 2>&1 || fail "xclip not found in PATH (needed for clipboard test)"
which xdotool >/dev/null 2>&1 || fail "xdotool not found in PATH"
which import >/dev/null 2>&1 || fail "ImageMagick import not found in PATH"
[ -x target/debug/tadd ] || fail "target/debug/tadd missing (cargo build first)"
[ -x target/debug/taddctl ] || fail "target/debug/taddctl missing (cargo build first)"
[ -x target/debug/tadterm ] || fail "target/debug/tadterm missing (cargo build first)"

echo "[1] daemon (fish, 80x20) + live window (calm)"
target/debug/tadd --shell /bin/fish --cols 80 --rows 20 --state "$TADD_STATE" >"$TMP/tadd.log" 2>&1 &
DAD_PID=$!
for i in $(seq 1 50); do [ -S "$TADD_SOCK" ] && break; sleep 0.1; done
[ -S "$TADD_SOCK" ] || fail "no socket"
sleep 0.7
ctl wait --pane 0 --idle 300 --timeout 4000 >/dev/null || true
target/debug/tadterm --theme calm >"$TMP/win.log" 2>&1 &
WIN_PID=$!
for i in $(seq 1 60); do WIN=$(DISPLAY=:0 xdotool search --name 'tadterm' 2>/dev/null | head -1); [ -n "$WIN" ] && break; sleep 0.1; done
[ -n "$WIN" ] || fail "window not found"
sleep 1.5
focus_win "$WIN" || fail "cannot focus window"
echo "window $WIN, x11 focus $(DISPLAY=:0 xdotool getwindowfocus)"
echo "layout: window 1200x800, HUD 28, pane 0 body at (0,44), cell 8x16; cell (2,2) center = (20,84)"
[ "$(mouse_mode)" = 0 ] || fail "initial mouse_mode is not 0 (got $(mouse_mode))"
echo "initial mouse_mode=0: OK"

echo "[2] pane enables 1000+1006 and runs cat -v; click cell (2,2) -> SGR press/release"
# MOUSE-TXT stays on row 0 for the later selection checks; mouse reports land
# in cat -v on row 1 as literal ^[[<... M/m.
MCMD=": ; clear; printf 'MOUSE-TXT\n'; printf '\033[?1000h\033[?1006h'; stty -echo -icanon min 1 time 0; cat -v"
SETUP_OK=0
for _a in 1 2 3; do
  # Stray keystrokes can land before our line if the desktop steals focus;
  # send ETX + retry, and keep a dummy `: ;` so a prefix only corrupts that.
  ctl send --pane 0 $'\x03' >/dev/null 2>&1 || true
  sleep 0.3
  ctl send-line --pane 0 "$MCMD" >/dev/null || fail "send-line mouse cat"
  if wait_mouse_mode 9 && sleep 0.5 \
     && ctl wait --pane 0 --contains "MOUSE-TXT" --timeout 3000 >/dev/null \
     && [ "$(ctl snapshot --pane 0 | head -1)" = "MOUSE-TXT" ]; then
    SETUP_OK=1
    break
  fi
  sleep 0.3
done
[ "$SETUP_OK" = 1 ] || fail "frame.mouse_mode != 9 / MOUSE-TXT not on row 0 after ?1000h?1006h"
sleep 0.4
echo "frame.mouse_mode == 9 after ?1000h?1006h: OK"
shot s7-mouse-on.png >/dev/null

PRESS_OK=0
for _a in 1 2 3 4 5 6 7 8; do
  focus_win "$WIN" >/dev/null 2>&1 || continue
  move_px 300 300
  focus_win "$WIN" >/dev/null 2>&1 || continue
  click_px 20 84 || continue
  sleep 0.35
  SNAP=$(ctl snapshot --pane 0)
  if echo "$SNAP" | grep -Fq '^[[<0;3;3M' && echo "$SNAP" | grep -Fq '^[[<0;3;3m'; then
    PRESS_OK=1
    break
  fi
  sleep 0.3
done
if [ "$PRESS_OK" != 1 ]; then
  echo "--- snapshot after click:"; ctl snapshot --pane 0 | cat -v | head -20
  fail "SGR mouse press/release reports (^[[<0;3;3M / m) not in cat -v output"
fi
echo "click cell (2,2) -> SGR press ^[[<0;3;3M + release ^[[<0;3;3m: OK"
shot s7-mouse-press.png >/dev/null

echo "[3] wheel up over cell (2,2) -> SGR wheel ^[[<64;3;3M"
WHEEL_OK=0
for _a in 1 2 3 4 5 6 7 8; do
  focus_win "$WIN" >/dev/null 2>&1 || continue
  move_px 20 84 || continue
  win_focused || continue
  DISPLAY=:0 xdotool click 4
  sleep 0.4
  SNAP=$(ctl snapshot --pane 0)
  if echo "$SNAP" | grep -Fq '^[[<64;3;3M'; then WHEEL_OK=1; break; fi
  sleep 0.3
done
if [ "$WHEEL_OK" != 1 ]; then
  echo "--- snapshot after wheel:"; ctl snapshot --pane 0 | cat -v | head -20
  fail "SGR wheel-up report ^[[<64;3;3M not in cat -v output"
fi
echo "wheel up -> ^[[<64;3;3M: OK"
shot s7-mouse-wheel.png >/dev/null

echo "[4] Shift+drag over MOUSE-TXT = local live selection (not sent as mouse); y copies"
SHIFT_OK=0
CLIP=""
for _a in 1 2 3 4 5 6 7 8; do
  focus_win "$WIN" >/dev/null 2>&1 || continue
  printf '' | xclip -selection clipboard >/dev/null 2>&1 || true
  move_px 300 300
  focus_win "$WIN" >/dev/null 2>&1 || continue
  win_focused || continue
  DISPLAY=:0 xdotool keydown shift
  sleep 0.15
  drag_px 2 52 70 52 || { DISPLAY=:0 xdotool keyup shift 2>/dev/null; continue; }
  DISPLAY=:0 xdotool keyup shift
  sleep 0.2
  shot s7-shift-select.png >/dev/null
  send_key y
  sleep 0.7
  CLIP=$(clip_read)
  if [ "$CLIP" = "MOUSE-TXT" ]; then SHIFT_OK=1; break; fi
  send_key Escape
  sleep 0.25
done
echo "clipboard after Shift+drag + y: [$CLIP]"
[ "$SHIFT_OK" = 1 ] || fail "Shift+drag local selection copy mismatch (got [$CLIP], expected MOUSE-TXT)"
# Mouse-mode app must not have received the shift-drag as mouse reports:
# snapshot still only has the earlier press/release/wheel sequences.
SNAP=$(ctl snapshot --pane 0)
echo "$SNAP" | grep -Fq '^[[<0;3;3M' || fail "press report vanished"
[ "$(echo "$SNAP" | grep -o -F '0;3;3M' | wc -l)" = "1" ] || fail "Shift+drag leaked mouse report to the app"
send_key Escape
sleep 0.4
echo "Shift+drag local select copied MOUSE-TXT and sent no mouse report: OK"

echo "[5] Ctrl+C stops cat; shell disables 1000+1006 -> mouse_mode 0; click does not report"
focus_win "$WIN" || fail "cannot focus window for Ctrl+C"
send_key ctrl+c
sleep 0.6
ctl send-line --pane 0 "printf '\033[?1000l\033[?1006l'" >/dev/null || fail "send-line disable mouse"
wait_mouse_mode 0 || fail "frame.mouse_mode != 0 after ?1000l?1006l"
ctl wait --pane 0 --idle 300 --timeout 3000 >/dev/null || true
sleep 0.4
echo "frame.mouse_mode == 0 after ?1000l?1006l: OK"
SNAP_BASE=$(ctl snapshot --pane 0)
PRESS_COUNT_BASE=$(echo "$SNAP_BASE" | grep -o -F '0;3;3M' | wc -l)
OFF_OK=0
for _a in 1 2 3 4 5 6; do
  focus_win "$WIN" >/dev/null 2>&1 || continue
  click_px 20 84 || continue
  sleep 0.4
  SNAP_AFTER=$(ctl snapshot --pane 0)
  PRESS_COUNT_AFTER=$(echo "$SNAP_AFTER" | grep -o -F '0;3;3M' | wc -l)
  if [ "$PRESS_COUNT_AFTER" = "$PRESS_COUNT_BASE" ]; then
    OFF_OK=1
    break
  fi
  sleep 0.3
done
[ "$OFF_OK" = 1 ] || {
  echo "--- snapshot before:"; echo "$SNAP_BASE" | cat -v | head -10
  echo "--- snapshot after:"; ctl snapshot --pane 0 | cat -v | head -10
  fail "click in pane body with mouse_mode=0 still produced a mouse report"
}
# Note: earlier cat -v output still contains ^[[< so only the count/absence of
# new reports is asserted; a fresh snapshot without ^[[< is impossible because
# the old cat output is still on the screen.
echo "click with mouse_mode=0 adds no mouse report: OK (press count $PRESS_COUNT_BASE -> $PRESS_COUNT_AFTER)"
shot s7-mouse-off.png >/dev/null

echo "[6] mouse_mode=0: plain drag selection + y still copies (S5 behaviour)"
NORM_OK=0
CLIP=""
for _a in 1 2 3 4 5 6 7 8; do
  focus_win "$WIN" >/dev/null 2>&1 || continue
  printf '' | xclip -selection clipboard >/dev/null 2>&1 || true
  drag_px 2 52 70 52 || continue
  send_key y
  sleep 0.7
  CLIP=$(clip_read)
  if [ "$CLIP" = "MOUSE-TXT" ]; then NORM_OK=1; break; fi
  send_key Escape
  sleep 0.25
done
echo "clipboard after plain drag + y: [$CLIP]"
[ "$NORM_OK" = 1 ] || fail "plain live selection copy mismatch after mouse_mode off (got [$CLIP])"
send_key Escape
sleep 0.3
shot s7-normal-select.png >/dev/null
echo "plain drag selection + y copy still works: OK"

echo "[7] stderr check (live run)"
if [ -s "$TMP/win.log" ]; then
  echo "--- win.log:"; cat "$TMP/win.log"
fi
if grep -Eiq "panic|tadterm: daemon error" "$TMP/win.log" "$TMP/tadd.log" 2>/dev/null; then
  echo "--- tadd.log:"; cat "$TMP/tadd.log"
  fail "errors in logs"
fi
kill "$WIN_PID" 2>/dev/null; WIN_PID=""
kill "$DAD_PID" 2>/dev/null; DAD_PID=""
wait 2>/dev/null
sleep 0.5

echo "[8] tadterm unit tests: mouse encoder/routing + kitty bit2"
MOUSE_OUT=$(cargo test -p tadterm mouse 2>&1) || { echo "$MOUSE_OUT" | tail -30; fail "cargo test -p tadterm mouse failed"; }
echo "$MOUSE_OUT" | grep -E "^test mouse::|test result:" | head -20
echo "$MOUSE_OUT" | grep -q "test result: ok" || { echo "$MOUSE_OUT" | tail -30; fail "tadterm mouse tests not ok"; }
echo "$MOUSE_OUT" | grep -q "mouse::tests::sgr_press_release_buttons_and_coords" || { echo "$MOUSE_OUT" | tail -30; fail "mouse unit tests did not run"; }
KEY_OUT=$(cargo test -p tadterm kitty_alternate_keys_bit2 2>&1) || { echo "$KEY_OUT" | tail -30; fail "cargo test kitty bit2 failed"; }
echo "$KEY_OUT" | grep -E "^test keys::|test result:" | head -10
echo "$KEY_OUT" | grep -q "kitty_alternate_keys_bit2 ... ok" || { echo "$KEY_OUT" | tail -30; fail "kitty bit2 test did not pass"; }
echo "tadterm mouse + kitty bit2 unit tests OK"

echo "[9] regressions: e2e_s2, e2e_s3, e2e_s4, e2e_s5, e2e_s6 (one retry each)"
run_regress() { # script tag
  local script=$1 tag=$2 out
  out=$(bash "scripts/$script" 2>&1) || out=$(bash "scripts/$script" 2>&1) || { echo "$out" | tail -30; fail "$script regression"; }
  echo "$out" | tail -3
  echo "$out" | grep -q "$tag" || { echo "$out" | tail -30; fail "$script did not print $tag"; }
}
run_regress e2e_s2.sh E2E_S2 OK
run_regress e2e_s3.sh E2E_S3 OK
run_regress e2e_s4.sh E2E_S4 OK
run_regress e2e_s5.sh E2E_S5 OK
run_regress e2e_s6.sh E2E_S6 OK

echo "[10] restore s2..s6 shots changed by the regression runs"
git checkout -- shots/s2-*.png shots/s3-*.png shots/s4-*.png shots/s5-*.png shots/s6-*.png 2>/dev/null || true

echo "E2E_S7 OK"
