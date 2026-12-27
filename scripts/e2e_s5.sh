#!/usr/bin/env bash
# E2E S5: client hyperlinks (OSC 8 underline/hover/click via TADD_OPEN_CMD),
# live-screen drag selection + copy (y / Ctrl+Shift+C), Esc clear, and the
# e2e_s2/e2e_s3/e2e_s4 regressions.
#
# Runs a live tadterm window on DISPLAY=:0 against a real tadd daemon (fish).
set -uo pipefail
cd "$(dirname "$0")/.."
ROOT=$PWD
export DISPLAY=:0
TMP=$(mktemp -d /tmp/tadd-e2e-s5.XXXXXX)
export TADD_SOCK=$TMP/tadd.sock
export TADD_STATE=$TMP/world.json
export XDG_CONFIG_HOME=$TMP/xdg
export TADD_OPEN_CMD="$ROOT/scripts/fake_open.sh"
export FAKE_OPEN_LOG=$TMP/fake_open.log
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
fail() { echo "E2E-S5 FAIL: $1"; exit 1; }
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
shot() { DISPLAY=:0 import -window "$WIN" "shots/$1" || fail "import $1"; ls -l "shots/$1"; }
clip_read() { DISPLAY=:0 xclip -selection clipboard -o 2>/dev/null || true; }
# Window-relative mouse helpers (client pixels).
move_px() {
  DISPLAY=:0 xdotool mousemove --sync --window "$WIN" "$1" "$2" || return 1
  sleep 0.25
}
click_px() {
  move_px "$1" "$2" || return 1
  DISPLAY=:0 xdotool mousedown 1 || return 1
  sleep 0.12
  DISPLAY=:0 xdotool mouseup 1 || return 1
  sleep 0.35
}
drag_px() {
  move_px "$1" "$2" || return 1
  DISPLAY=:0 xdotool mousedown 1 || return 1
  sleep 0.15
  DISPLAY=:0 xdotool mousemove --sync --window "$WIN" "$3" "$4" || return 1
  sleep 0.25
  DISPLAY=:0 xdotool mouseup 1 || return 1
  sleep 0.35
}

# Crop hash (ImageMagick raw RGB) for region-exact screenshot comparisons.
crop_hash() { convert "shots/$1" -crop "$2" +repage rgb:- 2>/dev/null | md5sum | cut -d' ' -f1; }

which xclip >/dev/null 2>&1 || fail "xclip not found in PATH (needed for clipboard test)"
[ -x target/debug/tadd ] || fail "target/debug/tadd missing (cargo build first)"
[ -x target/debug/taddctl ] || fail "target/debug/taddctl missing (cargo build first)"
[ -x target/debug/tadterm ] || fail "target/debug/tadterm missing (cargo build first)"
[ -x scripts/fake_open.sh ] || fail "scripts/fake_open.sh not executable"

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
echo "layout: window 1200x800, HUD 28, pane 0 body starts at (0,44), cell 8x16"

echo "[2] (a) OSC 8 hyperlink: underline/hover/click -> fake_open.sh log"
ctl send-line --pane 0 "clear; printf '\033]8;;https://example.org\007EXAMPLE\033]8;;\007\n'" >/dev/null || fail "send-line OSC8"
ctl wait --pane 0 --contains "EXAMPLE" --timeout 5000 >/dev/null || fail "EXAMPLE not in pane 0 snapshot"
ctl wait --pane 0 --idle 250 --timeout 2500 >/dev/null || true
sleep 0.4
rm -f "$FAKE_OPEN_LOG"
# Away from the link -> plain screenshot; over EXAMPLE (row 0 cols 0..6) -> hover.
HOVER_OK=0
for _a in 1 2 3 4 5 6; do
  focus_win "$WIN" >/dev/null 2>&1 || true
  move_px 300 300
  shot s5-link.png >/dev/null
  move_px 20 52
  shot s5-link-hover.png >/dev/null
  if ! cmp -s shots/s5-link.png shots/s5-link-hover.png \
     && [ "$(crop_hash s5-link.png 56x16+0+44)" != "$(crop_hash s5-link-hover.png 56x16+0+44)" ]; then
    HOVER_OK=1
    break
  fi
  sleep 0.3
done
[ "$HOVER_OK" = 1 ] || fail "hover highlight over link cells missing"
echo "hover highlight over link cells: OK"
# Click without drag on cell (0,2) of EXAMPLE -> opens through TADD_OPEN_CMD.
CLICK_OK=0
for _a in 1 2 3 4 5 6; do
  focus_win "$WIN" >/dev/null 2>&1 || true
  rm -f "$FAKE_OPEN_LOG"
  click_px 20 52
  for _i in $(seq 1 12); do
    if [ -s "$FAKE_OPEN_LOG" ] && grep -Fxq 'https://example.org' "$FAKE_OPEN_LOG"; then CLICK_OK=1; break; fi
    sleep 0.1
  done
  [ "$CLICK_OK" = 1 ] && break
  sleep 0.3
done
[ "$CLICK_OK" = 1 ] || {
  echo "fake_open log: [$(cat "$FAKE_OPEN_LOG" 2>/dev/null || true)]"
  fail "click on EXAMPLE did not open https://example.org"
}
echo "fake_open log contains https://example.org: OK ($(cat "$FAKE_OPEN_LOG"))"
shot s5-link-clicked.png
# A drag starting on the link selects text instead of opening it.
DRAG_OK=0
for _a in 1 2 3 4 5; do
  focus_win "$WIN" >/dev/null 2>&1 || true
  rm -f "$FAKE_OPEN_LOG"
  move_px 300 300
  drag_px 20 52 100 52
  sleep 0.4
  if [ ! -s "$FAKE_OPEN_LOG" ]; then DRAG_OK=1; break; fi
  sleep 0.3
done
[ "$DRAG_OK" = 1 ] || fail "drag on link opened the URI (must only select)"
echo "drag on link does not open: OK"
send_key Escape
sleep 0.4
shot s5-link-drag-cleared.png
[ "$(crop_hash s5-link-drag-cleared.png 56x16+0+44)" = "$(crop_hash s5-link.png 56x16+0+44)" ] || fail "Esc did not clear the drag selection on the link"

echo "[3] (b) live-screen drag selection + y copy + xclip readback + Esc clear"
ctl send-line --pane 0 "clear; printf 'LIVE-COPY\n'" >/dev/null || fail "send-line LIVE-COPY"
ctl wait --pane 0 --contains "LIVE-COPY" --timeout 5000 >/dev/null || fail "LIVE-COPY not on screen"
ctl wait --pane 0 --idle 250 --timeout 2500 >/dev/null || true
sleep 0.4
SNAP_BEFORE=$(ctl snapshot --pane 0 | md5sum | cut -d' ' -f1)
shot s5-live-plain.png
# LIVE-COPY is row 0 cols 0..8: drag cell (0,0) -> (0,8) on the live screen.
COPY_OK=0
for _a in 1 2 3 4 5; do
  focus_win "$WIN" >/dev/null 2>&1 || true
  drag_px 2 50 66 50
  shot s5-live-select.png >/dev/null
  printf '' | xclip -selection clipboard >/dev/null 2>&1 || true
  sleep 0.25
  send_key y
  sleep 0.7
  shot s5-live-copied.png >/dev/null
  CLIP=$(clip_read)
  if [ "$CLIP" = "LIVE-COPY" ]; then COPY_OK=1; break; fi
  send_key Escape
  sleep 0.25
done
CLIP=$(clip_read)
echo "clipboard after y: [$CLIP]"
[ "$COPY_OK" = 1 ] || fail "live selection copy mismatch (got [$CLIP], expected LIVE-COPY)"
SNAP_AFTER_COPY=$(ctl snapshot --pane 0 | md5sum | cut -d' ' -f1)
[ "$SNAP_BEFORE" = "$SNAP_AFTER_COPY" ] || fail "live selection copy keys leaked to the pty"
echo "pane 0 unchanged by selection/copy keys: OK"
# Wait for the copy status banner to expire, then Esc clears the selection
# highlight (row 0 cols 0..8 crop returns to the plain screen).
sleep 3.2
shot s5-live-before-esc.png
[ "$(crop_hash s5-live-before-esc.png 72x16+0+44)" != "$(crop_hash s5-live-plain.png 72x16+0+44)" ] || fail "live selection highlight not visible in pane row 0"
send_key Escape
sleep 0.5
shot s5-live-esc.png
cmp -s shots/s5-live-select.png shots/s5-live-esc.png && fail "Esc did not clear the live selection highlight"
[ "$(crop_hash s5-live-esc.png 72x16+0+44)" = "$(crop_hash s5-live-plain.png 72x16+0+44)" ] || fail "Esc did not clear the live selection highlight"
SNAP_AFTER_ESC=$(ctl snapshot --pane 0 | md5sum | cut -d' ' -f1)
[ "$SNAP_BEFORE" = "$SNAP_AFTER_ESC" ] || fail "Esc clearing live selection leaked to the pty"
# Ctrl+Shift+C copies too (drag again, then Ctrl+Shift+C).
CLIP2=""
for _a in 1 2 3 4 5; do
  focus_win "$WIN" >/dev/null 2>&1 || true
  printf '' | xclip -selection clipboard >/dev/null 2>&1 || true
  sleep 0.2
  drag_px 2 50 66 50
  send_key ctrl+shift+c
  sleep 0.7
  CLIP2=$(clip_read)
  [ "$CLIP2" = "LIVE-COPY" ] && break
  send_key Escape
  sleep 0.25
done
echo "clipboard after Ctrl+Shift+C: [$CLIP2]"
[ "$CLIP2" = "LIVE-COPY" ] || fail "Ctrl+Shift+C live copy mismatch (got [$CLIP2], expected LIVE-COPY)"
send_key Escape
sleep 0.4
shot s5-live-ctrlshiftc.png

echo "[4] stderr check (live run)"
if [ -s "$TMP/win.log" ]; then
  echo "--- win.log:"; cat "$TMP/win.log"
fi

echo "[5] (d) regression: e2e_s2, e2e_s3, e2e_s4 still pass"
kill "$WIN_PID" 2>/dev/null; WIN_PID=""
kill "$DAD_PID" 2>/dev/null; DAD_PID=""
wait 2>/dev/null
sleep 0.5
S2_OUT=$(bash scripts/e2e_s2.sh 2>&1) || S2_OUT=$(bash scripts/e2e_s2.sh 2>&1) || { echo "$S2_OUT" | tail -30; fail "e2e_s2 regression"; }
echo "$S2_OUT" | tail -3
echo "$S2_OUT" | grep -q 'E2E_S2 OK' || { echo "$S2_OUT" | tail -30; fail "e2e_s2 did not print E2E_S2 OK"; }
S3_OUT=$(bash scripts/e2e_s3.sh 2>&1) || S3_OUT=$(bash scripts/e2e_s3.sh 2>&1) || { echo "$S3_OUT" | tail -30; fail "e2e_s3 regression"; }
echo "$S3_OUT" | tail -3
echo "$S3_OUT" | grep -q 'E2E_S3 OK' || { echo "$S3_OUT" | tail -30; fail "e2e_s3 did not print E2E_S3 OK"; }
S4_OUT=$(bash scripts/e2e_s4.sh 2>&1) || S4_OUT=$(bash scripts/e2e_s4.sh 2>&1) || { echo "$S4_OUT" | tail -30; fail "e2e_s4 regression"; }
echo "$S4_OUT" | tail -3
echo "$S4_OUT" | grep -q 'E2E_S4 OK' || { echo "$S4_OUT" | tail -30; fail "e2e_s4 did not print E2E_S4 OK"; }

echo "[6] restore s2/s3/s4 shots changed by the regression runs"
git checkout -- shots/s2-*.png shots/s3-*.png shots/s4-*.png 2>/dev/null || true

echo "E2E_S5 OK"
