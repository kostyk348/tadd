#!/usr/bin/env bash
# E2E for S0: real daemon + tadterm window on DISPLAY=:0, real keyboard via xdotool.
# Evidence: shots/e2e-shot.png (headless render of the daemon screen),
#           shots/s0-live-calm.png (real window), shots/s0-live-rig.png.
set -uo pipefail
cd "$(dirname "$0")/.."
ROOT=$PWD
TMP=$(mktemp -d /tmp/tadd-e2e.XXXXXX)
export TADD_SOCK=$TMP/tadd.sock
DAD_PID=""
WIN_PID=""
cleanup() {
  [ -n "$WIN_PID" ] && kill "$WIN_PID" 2>/dev/null
  [ -n "$DAD_PID" ] && kill "$DAD_PID" 2>/dev/null
  wait 2>/dev/null
  rm -rf "$TMP"
}
trap cleanup EXIT
fail() { echo "E2E FAIL: $1"; exit 1; }

echo "[1] daemon (fish)"
target/debug/tadd --shell /bin/fish --cols 100 --rows 28 >"$TMP/tadd.log" 2>&1 &
DAD_PID=$!
for i in $(seq 1 50); do [ -S "$TADD_SOCK" ] && break; sleep 0.1; done
[ -S "$TADD_SOCK" ] || fail "no socket"

echo "[2] commands with color + cyrillic"
target/debug/taddctl send-line 'clear; echo "tadd S0 — живой терминал"; ls --color=always -la / | head -12' >/dev/null
target/debug/taddctl wait --idle 400 --timeout 5000 >/dev/null || true
target/debug/taddctl snapshot | head -16

echo "[3] headless --shot from live daemon"
target/debug/tadterm --socket "$TADD_SOCK" --session main --shot "$TMP/live.ppm" || fail "--shot"
convert "$TMP/live.ppm" shots/e2e-shot.png || fail "convert"
ls -l shots/e2e-shot.png

echo "[4] live window (calm) on DISPLAY=:0"
DISPLAY=:0 target/debug/tadterm --socket "$TADD_SOCK" --session main --theme calm >"$TMP/win.log" 2>&1 &
WIN_PID=$!
sleep 2
WIN=$(DISPLAY=:0 xdotool search --name 'tadterm' | head -1)
[ -n "$WIN" ] || fail "window not found"; echo "window id: $WIN"

echo "[5] real keyboard input through the window (xdotool/XTEST)"
DISPLAY=:0 xdotool windowactivate --sync "$WIN" 2>/dev/null || DISPLAY=:0 xdotool windowfocus "$WIN"
DISPLAY=:0 xdotool type --delay 25 'echo WIN-(math 40+2)'
DISPLAY=:0 xdotool key Return
if target/debug/taddctl wait --contains WIN-42 --timeout 5000 >/dev/null; then
  echo "keyboard OK: WIN-42 on screen"
else
  echo "keyboard FAILED: WIN-42 not on screen"; target/debug/taddctl snapshot | head -10; fail "keyboard"
fi

echo "[6] resize window -> daemon session resize"
DISPLAY=:0 xdotool windowsize "$WIN" 720 420
sleep 1
target/debug/taddctl list | head -3

echo "[7] screenshot of real window"
DISPLAY=:0 import -window "$WIN" shots/s0-live-calm.png || fail "import"
ls -l shots/s0-live-calm.png
kill "$WIN_PID" 2>/dev/null; wait "$WIN_PID" 2>/dev/null; WIN_PID=""

echo "[8] live window (rig theme)"
DISPLAY=:0 target/debug/tadterm --socket "$TADD_SOCK" --session main --theme rig >"$TMP/win2.log" 2>&1 &
WIN_PID=$!
sleep 2
WIN2=$(DISPLAY=:0 xdotool search --name 'tadterm' | head -1)
[ -n "$WIN2" ] || fail "rig window not found"
DISPLAY=:0 import -window "$WIN2" shots/s0-live-rig.png || fail "import rig"
ls -l shots/s0-live-rig.png
cat "$TMP/win.log" "$TMP/win2.log"

echo "E2E OK"
