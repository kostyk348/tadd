#!/usr/bin/env bash
# E2E S8: OSC 52 opt-in clipboard (TADD_OSC52=1 vs off), scroll view refresh
# after pane resize, block journal substring filter, split camera keeps the new
# pane visible, and the e2e_s2..e2e_s7 regressions (one retry each).
#
# Runs a live tadterm window on DISPLAY=:0 against a real tadd daemon (fish +
# shell/tadd.fish). Window 1200x800, HUD 28 px, pane 0 body at (0,44), 8x16 cells.
set -uo pipefail
cd "$(dirname "$0")/.."
ROOT=$PWD
export DISPLAY=:0
TMP=$(mktemp -d /tmp/tadd-e2e-s8.XXXXXX)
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
fail() { echo "E2E-S8 FAIL: $1"; exit 1; }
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
shot() { DISPLAY=:0 import -window "$WIN" "shots/$1" || fail "import $1"; ls -l "shots/$1"; }
shotq() { DISPLAY=:0 import -window "$WIN" "shots/$1" 2>/dev/null; }
clip_set() { printf '%s' "$1" | DISPLAY=:0 xclip -selection clipboard >/dev/null 2>&1 || true; }
clip_read() { DISPLAY=:0 xclip -selection clipboard -o 2>/dev/null || true; }
# Crop hash (ImageMagick raw RGB) for region-exact screenshot comparisons.
crop_hash() { convert "shots/$1" -crop "$2" +repage rgb:- 2>/dev/null | md5sum | cut -d' ' -f1; }
snap_md5() { ctl snapshot --pane "${1:-0}" | md5sum | cut -d' ' -f1; }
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
find_win() { # wait for a fresh tadterm window id (not $1), sets WIN
  local old=${1:-}
  for _i in $(seq 1 80); do
    for id in $(DISPLAY=:0 xdotool search --name 'tadterm' 2>/dev/null); do
      if [ "$id" != "$old" ]; then WIN=$id; return 0; fi
    done
    sleep 0.1
  done
  return 1
}
launch_win() { # logfile, on|off (TADD_OSC52)
  local log=$1 mode=${2:-off}
  if [ "$mode" = "on" ]; then
    TADD_OSC52=1 target/debug/tadterm --theme calm >"$TMP/$log" 2>&1 &
  else
    env -u TADD_OSC52 target/debug/tadterm --theme calm >"$TMP/$log" 2>&1 &
  fi
  WIN_PID=$!
}
stop_win() {
  local old=$WIN
  if [ -n "$WIN_PID" ]; then
    kill "$WIN_PID" 2>/dev/null
    wait "$WIN_PID" 2>/dev/null
  fi
  WIN_PID=""
  WIN=""
  for _i in $(seq 1 40); do
    if ! DISPLAY=:0 xdotool search --name 'tadterm' 2>/dev/null | grep -qx "${old:-none}"; then
      break
    fi
    sleep 0.1
  done
}
# JSON helpers over `taddctl blocks --json`.
py_blocks() {
  python3 -c '
import json,sys
mode=sys.argv[1]; cmd=sys.argv[3]; code=int(sys.argv[4])
j=json.load(sys.stdin)
bs=j.get("blocks", j) if isinstance(j, dict) else j
if mode=="id":
    for b in bs:
        if (b.get("cmd") or "").strip()==cmd and not b.get("running",False) and b.get("exit_code")==code:
            print(b["id"]); break
' "$1" x "$2" "$3" 2>/dev/null
}
wait_for_block() { # cmd exit timeout_ms -> newest matching completed id
  local cmd=$1 code=${2:-0} end=$(( $(date +%s%3N) + ${3:-8000} )) id=""
  while [ "$(date +%s%3N)" -lt "$end" ]; do
    id=$(ctl blocks --limit 200 --json 2>/dev/null | py_blocks id "$cmd" "$code")
    [ -n "$id" ] && { echo "$id"; return 0; }
    sleep 0.15
  done
  return 1
}
# OSC52 state of pane 0 from `--json snapshot`: `seq|data`
osc52_state() {
  ctl --json snapshot --pane 0 2>/dev/null | python3 -c '
import json,sys
f=json.load(sys.stdin).get("frame", {})
c=f.get("osc52") or {}
print("%s|%s" % (f.get("osc52_seq",0), c.get("data","")))
' 2>/dev/null || echo "err|"
}
wait_osc52_data() { # data, tries
  local want=$1 tries=${2:-60}
  for _i in $(seq 1 "$tries"); do
    [ "$(osc52_state | cut -d'|' -f2)" = "$want" ] && return 0
    sleep 0.1
  done
  return 1
}

which xclip >/dev/null 2>&1 || fail "xclip not found in PATH (needed for clipboard test)"
which xdotool >/dev/null 2>&1 || fail "xdotool not found in PATH"
which import >/dev/null 2>&1 || fail "ImageMagick import not found in PATH"
which fish >/dev/null 2>&1 || fail "fish not found in PATH"
[ -f shell/tadd.fish ] || fail "shell/tadd.fish missing"
[ -x target/debug/tadd ] || fail "target/debug/tadd missing (cargo build first)"
[ -x target/debug/taddctl ] || fail "target/debug/taddctl missing (cargo build first)"
[ -x target/debug/tadterm ] || fail "target/debug/tadterm missing (cargo build first)"
mkdir -p "$XDG_CONFIG_HOME/fish"
printf 'source %s/shell/tadd.fish\n' "$ROOT" > "$XDG_CONFIG_HOME/fish/config.fish"

echo "[1] daemon (fish + tadd.fish, 80x20) + window with TADD_OSC52=1"
target/debug/tadd --shell /bin/fish --cwd "$ROOT" --cols 80 --rows 20 --state "$TADD_STATE" >"$TMP/tadd.log" 2>&1 &
DAD_PID=$!
for i in $(seq 1 50); do [ -S "$TADD_SOCK" ] && break; sleep 0.1; done
[ -S "$TADD_SOCK" ] || fail "no socket"
sleep 0.8
ctl wait --pane 0 --idle 400 --timeout 5000 >/dev/null || true
TADD_OSC52=1 target/debug/tadterm --theme calm >"$TMP/win-on.log" 2>&1 &
WIN_PID=$!
find_win || fail "window (OSC52 on) not found"
sleep 1.5
focus_win "$WIN" || fail "cannot focus window"
echo "window $WIN, x11 focus $(DISPLAY=:0 xdotool getwindowfocus)"

echo "[2] OSC52 on: clipboard sentinel -> printf OSC 52 T1NDNTI= -> clipboard == OSC52"
CLIP_OK=0
for _a in 1 2 3; do
  focus_win "$WIN" >/dev/null 2>&1 || true
  clip_set "INITIAL-CLIP"
  sleep 0.3
  [ "$(clip_read)" = "INITIAL-CLIP" ] || continue
  ctl send-line --pane 0 "printf '\\e]52;c;T1NDNTI=\\a'" >/dev/null || fail "send-line OSC52"
  if wait_osc52_data "T1NDNTI=" 60; then
    for _i in $(seq 1 40); do
      if [ "$(clip_read)" = "OSC52" ]; then CLIP_OK=1; break; fi
      sleep 0.1
    done
  fi
  [ "$CLIP_OK" = 1 ] && break
  sleep 0.3
done
[ "$CLIP_OK" = 1 ] || {
  echo "clipboard after OSC52 on: [$(clip_read)] state=$(osc52_state)"
  fail "OSC52 on: clipboard != OSC52 (got [$(clip_read)])"
}
echo "TADD_OSC52=1: frame.osc52 set ($(osc52_state)) -> xclip clipboard == OSC52: OK"
shot s8-osc52-on.png >/dev/null

echo "[3] OSC52 off: relaunch without env -> print Q0xJUC1PRkYtUzg= -> clipboard stays OSC52"
stop_win
launch_win win-off.log off
find_win || fail "window (OSC52 off) not found"
sleep 1.5
focus_win "$WIN" || fail "cannot focus window (OSC52 off)"
[ "$(clip_read)" = "OSC52" ] || fail "precondition: clipboard should still be OSC52, got [$(clip_read)]"
ctl send-line --pane 0 "printf '\\e]52;c;Q0xJUC1PRkYtUzg=\\a'" >/dev/null || fail "send-line OSC52 off"
wait_osc52_data "Q0xJUC1PRkYtUzg=" 60 || fail "frame.osc52 not updated for OFF payload"
sleep 1.0
CLIP_OFF=$(clip_read)
[ "$CLIP_OFF" = "OSC52" ] || {
  echo "clipboard after OSC52 off: [$CLIP_OFF]"
  fail "OSC52 off: clipboard changed (got [$CLIP_OFF], expected OSC52)"
}
echo "TADD_OSC52 unset: frame.osc52 arrived ($(osc52_state)) but clipboard unchanged == OSC52: OK"
shot s8-osc52-off.png >/dev/null

echo "[4] scroll view refresh on pane resize (80 -> 100 cols), offset kept, view stays open"
# `sleep 30` keeps the shell from receiving SIGWINCH (fish would redraw its
# prompt and could add a line mid-comparison); it is interrupted before [5].
ctl send-line --pane 0 'clear; seq 1 200; sleep 30' >/dev/null || fail "send-line seq 1 200"
ctl wait --pane 0 --contains '200' --timeout 6000 >/dev/null || fail "seq 200 not on screen"
ctl wait --pane 0 --contains '137' --scrollback --timeout 4000 >/dev/null || true
ctl wait --pane 0 --idle 350 --timeout 3000 >/dev/null || true
sleep 0.4
ctl focus --pane 0 >/dev/null 2>&1 || true
SNAP_SCROLL=$(snap_md5 0)
shot s8-scroll-plain.png >/dev/null
OPEN_OK=0
for _a in 1 2 3 4; do
  focus_win "$WIN" >/dev/null 2>&1 || true
  prefix_key bracketleft
  sleep 0.5
  # `g` is idempotent (top): send it a few times in case Cinnamon steals focus
  # between key presses, so the scroll position is deterministically 0.
  for _g in 1 2 3; do send_key g; sleep 0.2; done
  sleep 0.3
  shotq s8-scroll-before.png
  # Scroll view renders the synthetic view: different from the live screen.
  if ! cmp -s shots/s8-scroll-before.png shots/s8-scroll-plain.png; then OPEN_OK=1; break; fi
  send_key q; sleep 0.3; send_key Escape; sleep 0.3
done
[ "$OPEN_OK" = 1 ] || fail "scroll view did not open (screenshot unchanged)"
[ "$(snap_md5 0)" = "$SNAP_SCROLL" ] || fail "scroll view open keys leaked to the pty"
ctl pane-resize --pane 0 --cols 100 --rows 20 >/dev/null || fail "pane-resize 100"
wait_world '[p["cols"] for p in w["panes"] if p["id"]==0] == [100]' || fail "pane 0 not 100 cols"
sleep 0.9
shot s8-scroll-resize.png >/dev/null
HASH_BEFORE=$(crop_hash s8-scroll-before.png '1200x772+0+28')
HASH_RESIZE=$(crop_hash s8-scroll-resize.png '1200x772+0+28')
[ "$HASH_BEFORE" != "$HASH_RESIZE" ] || fail "scroll view did not change after pane resize"
# Exit and re-enter (fresh snapshot at 100 cols, top) — the refreshed scroll
# view must render identically to a fresh one (pane area below HUD).
EXITED=0
for _a in 1 2 3; do
  focus_win "$WIN" >/dev/null 2>&1 || continue
  send_key q
  sleep 0.5
  shotq s8-scroll-exit.png
  if [ "$(crop_hash s8-scroll-exit.png '1200x772+0+28')" != "$HASH_RESIZE" ]; then EXITED=1; break; fi
done
[ "$EXITED" = 1 ] || fail "q did not exit the scroll view"
[ "$(snap_md5 0)" = "$SNAP_SCROLL" ] || fail "scroll view q leaked to the pty"
FRESH_OK=0
for _a in 1 2 3 4; do
  focus_win "$WIN" >/dev/null 2>&1 || true
  prefix_key bracketleft
  sleep 0.5
  for _g in 1 2 3; do send_key g; sleep 0.2; done
  sleep 0.3
  shotq s8-scroll-fresh.png
  HASH_FRESH=$(crop_hash s8-scroll-fresh.png '1200x772+0+28')
  if [ "$HASH_FRESH" != "$(crop_hash s8-scroll-exit.png '1200x772+0+28')" ]; then FRESH_OK=1; break; fi
  send_key q; sleep 0.3
done
[ "$FRESH_OK" = 1 ] || fail "fresh scroll view after resize did not open"
[ "$HASH_FRESH" = "$HASH_RESIZE" ] || {
  echo "crop hashes: resized-refresh=$HASH_RESIZE fresh=$HASH_FRESH before=$HASH_BEFORE"
  fail "refreshed scroll view differs from a freshly fetched 100-col snapshot"
}
[ "$(snap_md5 0)" = "$SNAP_SCROLL" ] || fail "scroll view resize keys leaked to the pty"
# Exit the fresh scroll view.
EXITED=0
for _a in 1 2 3; do
  focus_win "$WIN" >/dev/null 2>&1 || continue
  send_key q
  sleep 0.4
  shotq s8-scroll-exit2.png
  if [ "$(crop_hash s8-scroll-exit2.png '1200x772+0+28')" != "$HASH_FRESH" ]; then EXITED=1; break; fi
done
[ "$EXITED" = 1 ] || fail "q did not exit the fresh scroll view"
# Restore pane 0 to 80x20.
ctl pane-resize --pane 0 --cols 80 --rows 20 >/dev/null || fail "pane-resize 80"
wait_world '[p["cols"] for p in w["panes"] if p["id"]==0] == [80]' || fail "pane 0 not restored to 80 cols"
sleep 0.7
shot s8-scroll-restored.png >/dev/null
echo "scroll view stayed open across resize, refreshed snapshot matches fresh entry ($HASH_RESIZE): OK"

echo "[5] block journal filter: Ctrl+B g, '/' + FILTER-BETA, list narrows; Esc clears, stays open"
# Stop the `sleep 30` from [4] so pane 0 is back at the fish prompt.
ctl send --pane 0 $'\x03' >/dev/null 2>&1 || true
sleep 0.4
ctl wait --pane 0 --idle 400 --timeout 3000 >/dev/null || true
ctl focus --pane 0 >/dev/null 2>&1 || true
ctl send-line --pane 0 'clear' >/dev/null || fail "send-line clear"
sleep 0.3
ctl send-line --pane 0 'echo FILTER-ALPHA-8' >/dev/null || fail "send-line FILTER-ALPHA-8"
wait_for_block 'echo FILTER-ALPHA-8' 0 8000 >/dev/null || fail "no block for FILTER-ALPHA-8"
ctl send-line --pane 0 'echo FILTER-BETA-8' >/dev/null || fail "send-line FILTER-BETA-8"
wait_for_block 'echo FILTER-BETA-8' 0 8000 >/dev/null || fail "no block for FILTER-BETA-8"
ctl wait --pane 0 --contains 'FILTER-BETA-8' --timeout 5000 >/dev/null || fail "FILTER-BETA-8 not on screen"
ctl wait --pane 0 --idle 350 --timeout 3000 >/dev/null || true
sleep 0.4
ctl focus --pane 0 >/dev/null 2>&1 || true
SNAP_FILT=$(snap_md5 0)
shot s8-pane-before-blocks.png >/dev/null
FILT_OK=0
for _a in 1 2 3 4; do
  focus_win "$WIN" >/dev/null 2>&1 || true
  prefix_key g
  sleep 0.8
  shotq s8-blocks-all.png
  focus_win "$WIN" >/dev/null 2>&1 || continue
  send_key slash
  sleep 0.3
  focus_win "$WIN" >/dev/null 2>&1 || continue
  type_text 'FILTER-BETA'
  sleep 0.6
  shotq s8-blocks-filter.png
  if ! cmp -s shots/s8-blocks-all.png shots/s8-blocks-filter.png; then FILT_OK=1; break; fi
  send_key Escape; sleep 0.3; send_key Escape; sleep 0.3
done
[ "$FILT_OK" = 1 ] || fail "block filter did not change the overlay (screenshot identical)"
send_key Escape
sleep 0.6
shot s8-blocks-cleared.png >/dev/null
# Esc in filter clears the filter and leaves the overlay open: same overlay
# pixels as before filtering (crop around the overlay, HUD/cursor excluded).
HASH_ALL=$(crop_hash s8-blocks-all.png '1000x450+100+250')
HASH_CLEARED=$(crop_hash s8-blocks-cleared.png '1000x450+100+250')
[ "$HASH_ALL" = "$HASH_CLEARED" ] || {
  echo "overlay hashes: all=$HASH_ALL cleared=$HASH_CLEARED"
  fail "Esc did not clear the filter back to the full list (or closed the overlay)"
}
[ "$(snap_md5 0)" = "$SNAP_FILT" ] || fail "block journal/filter keys leaked to the pty"
# Close the overlay with Esc (now in list mode with empty filter).
send_key Escape
sleep 0.5
shot s8-blocks-closed.png >/dev/null
# Overlay closed: back to the live pane (differs from overlay shot).
! cmp -s shots/s8-blocks-closed.png shots/s8-blocks-all.png || fail "Esc did not close blocks overlay"
echo "filter narrowed list (shot differs), Esc restored full list and stayed open, pane unchanged: OK"

echo "[6] split (Ctrl+B n): new pane 1 fully inside the window at zoom 1 (camera adjusted)"
shot s8-presplit.png >/dev/null
SPLIT_OK=0
for _a in 1 2 3; do
  focus_win "$WIN" >/dev/null 2>&1 || true
  prefix_key n
  SPLIT_OK=1
  break
done
[ "$SPLIT_OK" = 1 ] || fail "could not send Ctrl+B n"
wait_world 'len(w["panes"]) == 2' || {
  echo "world after Ctrl+B n:"; ctl panes
  fail "Ctrl+B n did not create pane 1"
}
PANE1_OK=0
for _i in $(seq 1 50); do
  OUT=$(wjson | python3 -c '
import json,sys
w=json.load(sys.stdin)
c=w["camera"]
ps=[p for p in w["panes"] if p["id"]==1]
if len(w["panes"])!=2 or not ps:
    print("no pane 1"); sys.exit(1)
p=ps[0]; z=c["zoom"]
cw=round(8*z); ch=round(16*z)
x=round((p["x"]-c["x"])*cw)
top=round(28+(p["y"]-c["y"])*ch)
right=x+p["cols"]*cw
bottom=top+(p["rows"]+1)*ch
ok = abs(z-1.0)<1e-3 and x>=0 and right<=1200 and top>=28 and bottom<=800 and c["x"]>1.0
print("pane1 body=%dx%d at x=%d top=%d right=%d bottom=%d; cam=(%.2f,%.2f,%.2f) ok=%s" % (
    p["cols"], p["rows"], x, top, right, bottom, c["x"], c["y"], z, ok))
sys.exit(0 if ok else 1)
' 2>/dev/null) && { PANE1_OK=1; break; }
  sleep 0.15
done
echo "$OUT"
[ "$PANE1_OK" = 1 ] || {
  echo "world after split:"; ctl world
  fail "new pane 1 is not fully visible inside the 1200x800 window (camera not adjusted)"
}
sleep 0.5
shot s8-split.png >/dev/null
! cmp -s shots/s8-presplit.png shots/s8-split.png || fail "split screenshot did not change"
echo "new pane 1 visible inside window after Ctrl+B n (camera centered, zoom 1): OK"

echo "[7] logs (live run)"
for f in "$TMP/win-on.log" "$TMP/win-off.log"; do
  if [ -s "$f" ]; then echo "--- $(basename "$f"):"; cat "$f"; fi
done
if grep -Eiq "panic|tadterm: daemon error" "$TMP/win-on.log" "$TMP/win-off.log" "$TMP/tadd.log" 2>/dev/null; then
  echo "--- tadd.log:"; cat "$TMP/tadd.log"
  fail "errors in logs"
fi
kill "$WIN_PID" 2>/dev/null; WIN_PID=""
kill "$DAD_PID" 2>/dev/null; DAD_PID=""
wait 2>/dev/null
sleep 0.5

echo "[8] tadterm unit tests: osc52, blocks filter, split camera, scroll refresh"
for pat in osc52 blocks_overlay_filter ensure_pane_visible refresh_from_snapshot; do
  OUT=$(cargo test -p tadterm "$pat" 2>&1) || { echo "$OUT" | tail -30; fail "cargo test -p tadterm $pat failed"; }
  echo "$OUT" | grep -E "^test .* \.\.\. ok|test result:" | head -12
  echo "$OUT" | grep -q "test result: ok" || { echo "$OUT" | tail -30; fail "tadterm $pat tests not ok"; }
  echo "$OUT" | grep -Eq "test result: ok\. [1-9][0-9]* passed" || { echo "$OUT" | tail -20; fail "tadterm $pat tests did not run"; }
done
echo "tadterm S8 unit tests OK"

echo "[9] regressions: e2e_s2, e2e_s3, e2e_s4, e2e_s5, e2e_s6, e2e_s7 (one retry each)"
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
run_regress e2e_s7.sh E2E_S7 OK

echo "[10] restore s2..s7 shots changed by the regression runs"
git checkout -- shots/s2-*.png shots/s3-*.png shots/s4-*.png shots/s5-*.png shots/s6-*.png shots/s7-*.png 2>/dev/null || true

echo "E2E_S8 OK"
