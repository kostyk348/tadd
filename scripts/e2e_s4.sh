#!/usr/bin/env bash
# E2E S4: client I/O parity — underline styles/strike/cursor shapes, kitty
# keyboard encoding, scroll-view drag selection + clipboard copy, and the
# e2e_s2/e2e_s3 regressions.
#
# Runs a live tadterm window on DISPLAY=:0 against a real tadd daemon (fish).
set -uo pipefail
cd "$(dirname "$0")/.."
ROOT=$PWD
export DISPLAY=:0
TMP=$(mktemp -d /tmp/tadd-e2e-s4.XXXXXX)
export TADD_SOCK=$TMP/tadd.sock
export TADD_STATE=$TMP/world.json
export XDG_CONFIG_HOME=$TMP/xdg
DAD_PID=""
WIN_PID=""
WIN=""
cleanup() {
  [ -n "$WIN_PID" ] && kill "$WIN_PID" 2>/dev/null
  [ -n "$DAD_PID" ] && kill "$DAD_PID" 2>/dev/null
  wait 2>/dev/null
  rm -rf "$TMP"
}
trap cleanup EXIT
fail() { echo "E2E-S4 FAIL: $1"; exit 1; }
ctl() { target/debug/taddctl "$@"; }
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
prefix_key() { send_key ctrl+b; sleep 0.25; send_key "$1"; sleep 0.6; }
shot() { DISPLAY=:0 import -window "$WIN" "shots/$1" || fail "import $1"; ls -l "shots/$1"; }
clip_read() { DISPLAY=:0 xclip -selection clipboard -o 2>/dev/null || true; }
# Window-relative drag (client pixels) from (x1,y1) to (x2,y2).
drag_px() {
  DISPLAY=:0 xdotool mousemove --sync --window "$WIN" "$1" "$2" || return 1
  sleep 0.15
  DISPLAY=:0 xdotool mousedown 1 || return 1
  sleep 0.15
  DISPLAY=:0 xdotool mousemove --sync --window "$WIN" "$3" "$4" || return 1
  sleep 0.2
  DISPLAY=:0 xdotool mouseup 1 || return 1
  sleep 0.3
}

which xclip >/dev/null 2>&1 || fail "xclip not found in PATH (needed for clipboard test)"
[ -x target/debug/tadd ] || fail "target/debug/tadd missing (cargo build first)"
[ -x target/debug/taddctl ] || fail "target/debug/taddctl missing (cargo build first)"
[ -x target/debug/tadterm ] || fail "target/debug/tadterm missing (cargo build first)"

echo "[1] daemon (fish, 80x20) + live window"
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

echo "[2] (a) SGR 4:3 curly / 4:2 double / 4:4 dotted / 4:5 dashed / 4:1 single / SGR 9 strike"
ctl send-line --pane 0 "clear; printf '\\033[4:3mCURLY\\033[0m \\033[4:2mDOUBLE\\033[0m \\033[4:4mDOTTED\\033[0m \\033[4:5mDASHED\\033[0m \\033[4:1mSINGLE\\033[0m \\033[9mSTRIKE\\033[0m\\n'" >/dev/null || fail "send-line SGR"
for tok in CURLY DOUBLE DOTTED DASHED SINGLE STRIKE; do
  ctl wait --pane 0 --contains "$tok" --timeout 5000 >/dev/null || fail "missing $tok in pane 0 snapshot"
done
ctl wait --pane 0 --idle 250 --timeout 2000 >/dev/null || true
sleep 0.4
shot s4-underline.png
SNAP_SGR=$(ctl snapshot --pane 0)

echo "[2b] DECSCUSR steady bar (CSI 6 SP q) vs steady block (CSI 2 SP q) change the image"
# The loop prints nothing, so both screenshots share identical screen text and
# differ only by the cursor shape.
ctl send-line --pane 0 "for s in 6 2; do printf '\\033[%d q' \$s; sleep 2; end" >/dev/null || fail "send-line cursor loop"
sleep 0.9
shot s4-cursor-bar.png
sleep 1.9
shot s4-cursor-block.png
sleep 1.2
ctl wait --pane 0 --idle 300 --timeout 3000 >/dev/null || true
cmp -s shots/s4-cursor-bar.png shots/s4-cursor-block.png && fail "bar and block cursor screenshots are identical"
echo "cursor shape screenshots differ: OK"

echo "[3] (b) kitty keyboard: CSI > 1 u ; stty raw -echo ; cat -v ; press Esc and Ctrl+a"
ctl pane-new --x 82 --y 0 --cols 60 --rows 20 --shell /bin/fish >/dev/null || fail "pane-new failed"
sleep 0.6
ctl wait --pane 1 --idle 300 --timeout 4000 >/dev/null || true
ctl focus --pane 1 >/dev/null || fail "focus pane 1"
sleep 0.6
ctl send-line --pane 1 'printf "\033[>1u"; stty raw -echo; timeout 6 cat -v' >/dev/null || fail "send-line kitty"
sleep 0.9
focus_win "$WIN" || fail "cannot focus window for kitty test"
send_key Escape
sleep 0.35
send_key ctrl+a
sleep 0.5
SNAP_KITTY=$(ctl snapshot --pane 1)
echo "$SNAP_KITTY" | grep -q '27u' || { echo "$SNAP_KITTY"; fail "kitty Escape sequence (CSI 27u) not seen in cat -v output"; }
echo "$SNAP_KITTY" | grep -q '97;5u' || { echo "$SNAP_KITTY"; fail "kitty Ctrl+a sequence (CSI 97;5u) not seen in cat -v output"; }
echo "kitty sequences on pane 1: $(echo "$SNAP_KITTY" | grep -o '27u' | head -1) / $(echo "$SNAP_KITTY" | grep -o '97;5u' | head -1)"
shot s4-kitty.png

echo "[4] (c) scroll view drag selection + y copy + xclip readback"
ctl focus --pane 0 >/dev/null || fail "focus pane 0"
sleep 0.6
ctl send-line --pane 0 'clear; for i in (seq 1 60); echo SEL-ROW-$i; end' >/dev/null || fail "send-line rows"
ctl wait --pane 0 --contains 'SEL-ROW-60' --timeout 6000 >/dev/null || fail "SEL-ROW-60 not on screen"
ctl wait --pane 0 --idle 300 --timeout 3000 >/dev/null || true
sleep 0.4
BEFORE_SCROLL=$(ctl snapshot --pane 0 | md5sum | cut -d' ' -f1)
# Row 2 of the frame is what the scroll view shows at row 2 (entering it starts at
# the bottom); derive the expected token from the live snapshot so prompt lines
# cannot shift the assertion.
EXPECT_ROW=$(ctl snapshot --pane 0 | sed -n '3p' | grep -o 'SEL-ROW-[0-9]\+' | head -1)
[ -n "$EXPECT_ROW" ] || fail "row 2 of pane 0 does not contain a SEL-ROW token"
prefix_key bracketleft
sleep 0.7
# Pane 0 body starts at (0, HUD 28 + title 16 = 44), cell 8x16 px. Drag from
# col 0 to col 11 on row 2: viewport (4, 84) -> (92, 84).
drag_px 4 84 92 84 || fail "mouse drag failed"
shot s4-scroll-select.png
echo "dragged selection over row 2 (expect $EXPECT_ROW)"
# Scroll does not move the fixed selection (absolute snapshot coordinates).
send_key Page_Up
sleep 0.5
shot s4-scroll-scrolled.png
# Clear clipboard, copy with y, read back.
printf '' | xclip -selection clipboard >/dev/null 2>&1 || true
sleep 0.2
send_key y
sleep 0.7
shot s4-copied.png
CLIP=$(clip_read)
echo "clipboard after y: [$CLIP]"
case "$CLIP" in
  *"$EXPECT_ROW"*) echo "clipboard contains $EXPECT_ROW: OK" ;;
  *) fail "clipboard does not contain $EXPECT_ROW (got [$CLIP])" ;;
esac
AFTER_SCROLL=$(ctl snapshot --pane 0 | md5sum | cut -d' ' -f1)
[ "$BEFORE_SCROLL" = "$AFTER_SCROLL" ] || fail "scroll view/selection keys leaked to the pty"
echo "pane 0 unchanged by scroll selection/copy keys: yes"
# Jump back to the bottom so the selection is visible again, then Esc clears
# the selection (image changes) and a second Esc exits the scroll view.
send_key G
sleep 0.5
shot s4-scroll-visible.png
send_key Escape
sleep 0.5
shot s4-esc-clear.png
cmp -s shots/s4-scroll-visible.png shots/s4-esc-clear.png && fail "Esc did not clear the visible selection highlight"
send_key Escape
sleep 0.5
shot s4-scroll-exit.png
cmp -s shots/s4-scroll-select.png shots/s4-scroll-scrolled.png && fail "Page_Up did not change scroll view image"
AFTER_EXIT=$(ctl snapshot --pane 0 | md5sum | cut -d' ' -f1)
[ "$BEFORE_SCROLL" = "$AFTER_EXIT" ] || fail "scroll exit leaked keys to the pty"

echo "[5] stderr check (live run)"
if [ -s "$TMP/win.log" ]; then echo "--- win.log:"; cat "$TMP/win.log"; fi

echo "[6] (d) regression: e2e_s2 and e2e_s3 still pass"
# Stop our daemon/window first so the nested scripts find their own windows.
kill "$WIN_PID" 2>/dev/null; WIN_PID=""
kill "$DAD_PID" 2>/dev/null; DAD_PID=""
wait 2>/dev/null
sleep 0.5
S2_OUT=$(bash scripts/e2e_s2.sh 2>&1) || { echo "$S2_OUT" | tail -30; fail "e2e_s2 regression"; }
echo "$S2_OUT" | tail -3
echo "$S2_OUT" | grep -q 'E2E_S2 OK' || { echo "$S2_OUT" | tail -30; fail "e2e_s2 did not print E2E_S2 OK"; }
S3_OUT=$(bash scripts/e2e_s3.sh 2>&1) || { echo "$S3_OUT" | tail -30; fail "e2e_s3 regression"; }
echo "$S3_OUT" | tail -3
echo "$S3_OUT" | grep -q 'E2E_S3 OK' || { echo "$S3_OUT" | tail -30; fail "e2e_s3 did not print E2E_S3 OK"; }

echo "E2E_S4 OK"
