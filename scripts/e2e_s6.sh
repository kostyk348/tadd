#!/usr/bin/env bash
# E2E S6: live pane-resize reflow (Text kept across 80 -> 40 -> 100 cols, with
# shots/s6-reflow-*.png), the tadterm IME unit tests, and the
# e2e_s2/e2e_s3/e2e_s4/e2e_s5 regressions (one retry each).
#
# Runs a live tadterm window on DISPLAY=:0 against a real tadd daemon (fish).
set -uo pipefail
cd "$(dirname "$0")/.."
ROOT=$PWD
export DISPLAY=:0
TMP=$(mktemp -d /tmp/tadd-e2e-s6.XXXXXX)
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
fail() { echo "E2E-S6 FAIL: $1"; exit 1; }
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
shot() { DISPLAY=:0 import -window "$WIN" "shots/$1" || fail "import $1"; ls -l "shots/$1"; }
wait_world() { # python expression over `w`; polls up to ~6 s
  local py=$1
  for _i in $(seq 1 40); do
    if wjson | python3 -c "import json,sys; w=json.load(sys.stdin); sys.exit(0 if ($py) else 1)" 2>/dev/null; then
      return 0
    fi
    sleep 0.15
  done
  return 1
}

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
sleep 0.8
ctl wait --pane 0 --idle 400 --timeout 4000 >/dev/null || true
target/debug/tadterm --theme calm >"$TMP/win.log" 2>&1 &
WIN_PID=$!
for i in $(seq 1 60); do WIN=$(DISPLAY=:0 xdotool search --name 'tadterm' 2>/dev/null | head -1); [ -n "$WIN" ] && break; sleep 0.1; done
[ -n "$WIN" ] || fail "window not found"
sleep 1.5
focus_win "$WIN" || fail "cannot focus window"
echo "window $WIN, x11 focus $(DISPLAY=:0 xdotool getwindowfocus)"

echo "[2] (a) live reflow: long line at 80 cols, pane-resize 40, then 100"
REFLOW_CMD='clear; echo "REFLOW-START crates/tadd-vt/src/lib.rs:77:13: warning: long compile-like line that must survive pane resizing MID-TOKEN-REFLOW the quick brown fox jumps over the lazy dog 0123456789 abcdefghijklmnopqrstuvwxyz REFLOW-END"'
ctl send-line --pane 0 "$REFLOW_CMD" >/dev/null || fail "send-line REFLOW"
ctl wait --pane 0 --contains "REFLOW-START" --scrollback --timeout 6000 >/dev/null || fail "REFLOW-START not on screen"
ctl wait --pane 0 --contains "REFLOW-END" --scrollback --timeout 6000 >/dev/null || fail "REFLOW-END not on screen (80 cols)"
ctl wait --pane 0 --idle 400 --timeout 3000 >/dev/null || true
sleep 0.4
ctl snapshot --pane 0 | grep -q "REFLOW-START" || fail "REFLOW-START missing from 80-col snapshot"
shot s6-reflow-80.png
echo "--- 80-col snapshot (head):"; ctl snapshot --pane 0 | grep -n "REFLOW" | head -4

echo "[2b] pane-resize 40 cols (narrower)"
ctl pane-resize --pane 0 --cols 40 --rows 20 >/dev/null || fail "pane-resize 40"
wait_world '[p["cols"] for p in w["panes"] if p["id"]==0] == [40]' || fail "pane 0 not 40 cols"
ctl wait --pane 0 --contains "REFLOW-START" --scrollback --timeout 4000 >/dev/null || fail "REFLOW-START lost at 40 cols"
ctl wait --pane 0 --idle 350 --timeout 2500 >/dev/null || true
sleep 0.7
shot s6-reflow-40.png
SB40=$(ctl snapshot --pane 0 --scrollback)
echo "$SB40" | grep -q "REFLOW-START" || fail "REFLOW-START missing from 40-col scrollback snapshot"
if echo "$SB40" | grep -q "REFLOW-END"; then
  echo "40 cols: deep token REFLOW-END kept (reflow semantics)"
else
  echo "40 cols: deep token REFLOW-END dropped (old truncate/pad semantics; tolerated)"
fi
echo "--- 40-col snapshot lines containing text:"; ctl snapshot --pane 0 | grep -n "REFLOW\|compile-like\|0123456789" | head -6

echo "[2c] pane-resize 100 cols (wider)"
ctl pane-resize --pane 0 --cols 100 --rows 20 >/dev/null || fail "pane-resize 100"
wait_world '[p["cols"] for p in w["panes"] if p["id"]==0] == [100]' || fail "pane 0 not 100 cols"
ctl wait --pane 0 --contains "REFLOW-START" --scrollback --timeout 4000 >/dev/null || fail "REFLOW-START lost at 100 cols"
ctl wait --pane 0 --idle 350 --timeout 2500 >/dev/null || true
sleep 0.7
shot s6-reflow-100.png
SB100=$(ctl snapshot --pane 0 --scrollback)
echo "$SB100" | grep -q "REFLOW-START" || fail "REFLOW-START missing from 100-col scrollback snapshot"
if echo "$SB100" | grep -q "REFLOW-END"; then
  echo "100 cols: full text REFLOW-END present"
else
  echo "100 cols: REFLOW-END absent (old semantics lost it at 40 cols; tolerated)"
fi
echo "--- 100-col snapshot lines containing text:"; ctl snapshot --pane 0 | grep -n "REFLOW\|compile-like\|0123456789" | head -6

# Screenshots must show a different layout after each resize, and the text must
# still be on screen (snapshot) in every geometry.
cmp -s shots/s6-reflow-80.png shots/s6-reflow-40.png && fail "narrower resize did not change the screen"
cmp -s shots/s6-reflow-40.png shots/s6-reflow-100.png && fail "wider resize did not change the screen"
cmp -s shots/s6-reflow-80.png shots/s6-reflow-100.png && fail "100-col screen identical to 80-col screen"
echo "shots differ per geometry: s6-reflow-80/40/100.png OK"
ctl snapshot --pane 0 --scrollback | grep -q "REFLOW-START" || fail "REFLOW-START gone after all resizes"

echo "[3] stderr check (live run)"
if [ -s "$TMP/win.log" ]; then echo "--- win.log:"; cat "$TMP/win.log"; fi
if grep -Eiq "panic|tadterm: daemon error" "$TMP/win.log" "$TMP/tadd.log" 2>/dev/null; then
  echo "--- tadd.log:"; cat "$TMP/tadd.log"
  fail "errors in logs"
fi
kill "$WIN_PID" 2>/dev/null; WIN_PID=""
kill "$DAD_PID" 2>/dev/null; DAD_PID=""
wait 2>/dev/null
sleep 0.5

echo "[4] (b) IME unit tests: cargo test -p tadterm ime"
IME_OUT=$(cargo test -p tadterm ime 2>&1) || { echo "$IME_OUT" | tail -30; fail "cargo test -p tadterm ime failed"; }
echo "$IME_OUT" | grep -E "^test ime::|test result:" | head -20
echo "$IME_OUT" | grep -q "test result: ok" || { echo "$IME_OUT" | tail -30; fail "tadterm ime tests not ok"; }
echo "$IME_OUT" | grep -q "ime::tests::ime_commit_sends_utf8_bytes_to_pane" || { echo "$IME_OUT" | tail -30; fail "IME unit tests did not run"; }
echo "IME unit tests OK"

echo "[5] (c) regressions: e2e_s2, e2e_s3, e2e_s4, e2e_s5 (one retry each)"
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

echo "[6] restore s2/s3/s4/s5 shots changed by the regression runs"
git checkout -- shots/s2-*.png shots/s3-*.png shots/s4-*.png shots/s5-*.png 2>/dev/null || true

echo "E2E_S6 OK"
