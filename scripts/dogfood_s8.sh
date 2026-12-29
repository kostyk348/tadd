#!/usr/bin/env bash
# Dogfood S8 — shorter re-run of the S6 workday scenario plus the new S8
# behaviour: OSC 52 opt-in (TADD_OSC52=1) set + clear through xclip, scroll
# view refresh on pane resize, block journal substring filter, split camera
# keeping the new pane inside the window. Real tadd daemon (fish +
# shell/tadd.fish) and live tadterm window on DISPLAY=:0, 1200x800.
# Prints timings and `DOGFOOD_S8 OK`.
set -uo pipefail
cd "$(dirname "$0")/.."
ROOT=$PWD
export DISPLAY=:0
TMP=$(mktemp -d /tmp/tadd-dogfood-s8.XXXXXX)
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
fail() {
  echo "DOGFOOD_S8 FAIL: $1"
  echo "--- win.log:"; cat "$TMP/win.log" 2>/dev/null || true
  echo "--- tadd.log:"; cat "$TMP/tadd.log" 2>/dev/null || true
  exit 1
}
ctl() { target/debug/taddctl "$@"; }
wjson() { ctl world --json; }
TIMINGS=()
STEP_LABEL=""
STEP_T0=0
TOTAL_T0=$(date +%s%3N)
step_begin() {
  STEP_LABEL=$2
  STEP_T0=$(date +%s%3N)
  echo
  echo "=== [$1] $2"
}
step_end() {
  local ms=$(( $(date +%s%3N) - STEP_T0 ))
  TIMINGS+=("[$1] $STEP_LABEL: ${ms} ms")
  echo "--- step [$1] ${STEP_LABEL}: ${ms} ms"
}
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
shot() { DISPLAY=:0 import -window "$WIN" "shots/$1" || fail "import $1"; }
shotq() { DISPLAY=:0 import -window "$WIN" "shots/$1" 2>/dev/null; }
clip_set() { printf '%s' "$1" | DISPLAY=:0 xclip -selection clipboard >/dev/null 2>&1 || true; }
clip_read() { DISPLAY=:0 xclip -selection clipboard -o 2>/dev/null || true; }
crop_hash() { convert "shots/$1" -crop "$2" +repage rgb:- 2>/dev/null | md5sum | cut -d' ' -f1; }
snap_md5() { ctl snapshot --pane "${1:-0}" | md5sum | cut -d' ' -f1; }
wait_world() {
  local py=$1
  for _i in $(seq 1 40); do
    if wjson | python3 -c "import json,sys; w=json.load(sys.stdin); sys.exit(0 if ($py) else 1)" 2>/dev/null; then
      return 0
    fi
    sleep 0.15
  done
  return 1
}
wait_for_block() { # cmd exit timeout_ms
  local cmd=$1 code=${2:-0} end=$(( $(date +%s%3N) + ${3:-8000} ))
  while [ "$(date +%s%3N)" -lt "$end" ]; do
    local id
    id=$(ctl blocks --limit 200 --json 2>/dev/null | python3 -c '
import json,sys
cmd=sys.argv[1]; code=int(sys.argv[2])
j=json.load(sys.stdin)
bs=j.get("blocks", j) if isinstance(j, dict) else j
for b in bs:
    if (b.get("cmd") or "").strip()==cmd and not b.get("running",False) and b.get("exit_code")==code:
        print(b["id"]); break
' "$cmd" "$code" 2>/dev/null)
    [ -n "$id" ] && { echo "$id"; return 0; }
    sleep 0.15
  done
  return 1
}
osc52_state() { # "seq|data"
  ctl --json snapshot --pane 0 2>/dev/null | python3 -c '
import json,sys
f=json.load(sys.stdin).get("frame", {})
c=f.get("osc52") or {}
print("%s|%s" % (f.get("osc52_seq",0), c.get("data","")))
' 2>/dev/null || echo "err|"
}
wait_osc52() { # seq_gt data tries
  local gt=$1 want=$2 tries=${3:-60} st seq data
  for _i in $(seq 1 "$tries"); do
    st=$(osc52_state); seq=${st%%|*}; data=${st#*|}
    if [ "$seq" != "err" ] && [ "$seq" -gt "$gt" ] && [ "$data" = "$want" ]; then return 0; fi
    sleep 0.1
  done
  return 1
}

which xclip >/dev/null 2>&1 || fail "xclip not found in PATH"
which xdotool >/dev/null 2>&1 || fail "xdotool not found in PATH"
which import >/dev/null 2>&1 || fail "ImageMagick import not found in PATH"
which fish >/dev/null 2>&1 || fail "fish not found in PATH"
[ -f shell/tadd.fish ] || fail "shell/tadd.fish missing"
[ -x target/debug/tadd ] || fail "target/debug/tadd missing (cargo build first)"
[ -x target/debug/taddctl ] || fail "target/debug/taddctl missing (cargo build first)"
[ -x target/debug/tadterm ] || fail "target/debug/tadterm missing (cargo build first)"
mkdir -p "$XDG_CONFIG_HOME/fish"
printf 'source %s/shell/tadd.fish\n' "$ROOT" > "$XDG_CONFIG_HOME/fish/config.fish"

step_begin 1 "daemon (fish + tadd.fish, 80x20) + window with TADD_OSC52=1"
target/debug/tadd --shell /bin/fish --cwd "$ROOT" --cols 80 --rows 20 --state "$TADD_STATE" >"$TMP/tadd.log" 2>&1 &
DAD_PID=$!
for i in $(seq 1 50); do [ -S "$TADD_SOCK" ] && break; sleep 0.1; done
[ -S "$TADD_SOCK" ] || fail "no socket"
sleep 0.8
ctl wait --pane 0 --idle 400 --timeout 5000 >/dev/null || true
TADD_OSC52=1 target/debug/tadterm --theme calm >"$TMP/win.log" 2>&1 &
WIN_PID=$!
for i in $(seq 1 60); do WIN=$(DISPLAY=:0 xdotool search --name 'tadterm' 2>/dev/null | head -1); [ -n "$WIN" ] && break; sleep 0.1; done
[ -n "$WIN" ] || fail "window not found"
sleep 1.5
focus_win "$WIN" || fail "cannot focus window"
echo "window $WIN, x11 focus $(DISPLAY=:0 xdotool getwindowfocus)"
step_end 1

step_begin 2 "workday start: git status / ls in pane 0"
ctl send-line --pane 0 'clear; git status --short | head -5; ls' >/dev/null || fail "send-line git status/ls"
ctl wait --pane 0 --contains 'Cargo.toml' --timeout 6000 >/dev/null || fail "ls output (Cargo.toml) not in pane 0"
ctl wait --pane 0 --idle 350 --timeout 3000 >/dev/null || true
sleep 0.4
ctl snapshot --pane 0 | grep -q 'Cargo.toml' || fail "Cargo.toml not in snapshot"
shot s8-dogfood-workday.png
echo "git status/ls rendered ($(ctl snapshot --pane 0 | wc -l) screen lines)"
step_end 2

step_begin 3 "OSC 52 opt-in (TADD_OSC52=1): set T1NDNTI= -> clipboard OSC52; empty data -> clear"
clip_set "SENTINEL-S8"
sleep 0.3
[ "$(clip_read)" = "SENTINEL-S8" ] || fail "clipboard sentinel not set (got [$(clip_read)])"
SEQ0=$(osc52_state | cut -d'|' -f1)
ctl send-line --pane 0 "printf '\\e]52;c;T1NDNTI=\\a'" >/dev/null || fail "send-line OSC52 set"
wait_osc52 "${SEQ0:-0}" "T1NDNTI=" 60 || fail "frame.osc52 did not become T1NDNTI= ($(osc52_state))"
SET_OK=0
for _i in $(seq 1 40); do
  if [ "$(clip_read)" = "OSC52" ]; then SET_OK=1; break; fi
  sleep 0.1
done
[ "$SET_OK" = 1 ] || fail "clipboard != OSC52 after OSC 52 set (got [$(clip_read)])"
echo "OSC 52 set: state=$(osc52_state) -> xclip == OSC52: OK"
shot s8-dogfood-osc52.png
SEQ1=$(osc52_state | cut -d'|' -f1)
ctl send-line --pane 0 "printf '\\e]52;c;\\a'" >/dev/null || fail "send-line OSC52 clear"
wait_osc52 "$SEQ1" "" 60 || fail "frame.osc52 empty clear did not arrive ($(osc52_state))"
CLR_OK=0
for _i in $(seq 1 40); do
  if [ -z "$(clip_read)" ]; then CLR_OK=1; break; fi
  sleep 0.1
done
[ "$CLR_OK" = 1 ] || fail "clipboard not cleared by empty OSC 52 (got [$(clip_read)])"
echo "OSC 52 empty data: state=$(osc52_state) -> clipboard cleared: OK"
step_end 3

step_begin 4 "scrollback: Ctrl+B [ + g top; pane-resize 80->100 refreshes scroll view in place; search 137 jump"
# `sleep 30` keeps fish from redrawing its prompt on SIGWINCH during the
# resize comparison; it is interrupted before the block-journal step.
ctl send-line --pane 0 'clear; seq 1 200; sleep 30' >/dev/null || fail "send-line seq 1 200"
ctl wait --pane 0 --contains '200' --timeout 6000 >/dev/null || fail "seq 200 not on screen"
ctl wait --pane 0 --contains '137' --scrollback --timeout 4000 >/dev/null || true
ctl wait --pane 0 --idle 350 --timeout 3000 >/dev/null || true
sleep 0.4
ctl focus --pane 0 >/dev/null 2>&1 || true
SNAP4=$(snap_md5 0)
shot s8-dogfood-plain.png
SCROLL_OK=0
for _a in 1 2 3 4; do
  focus_win "$WIN" >/dev/null 2>&1 || true
  prefix_key bracketleft
  sleep 0.5
  for _g in 1 2 3; do send_key g; sleep 0.2; done
  sleep 0.3
  shotq s8-dogfood-scroll-top.png
  if ! cmp -s shots/s8-dogfood-plain.png shots/s8-dogfood-scroll-top.png; then SCROLL_OK=1; break; fi
  send_key q; sleep 0.3; send_key Escape; sleep 0.3
done
[ "$SCROLL_OK" = 1 ] || fail "scroll view (Ctrl+B [ ; g) did not change the screen"
ctl pane-resize --pane 0 --cols 100 --rows 20 >/dev/null || fail "pane-resize 100"
wait_world '[p["cols"] for p in w["panes"] if p["id"]==0] == [100]' || fail "pane 0 not 100 cols"
sleep 0.9
shot s8-dogfood-scroll-resize.png
H_RESIZE=$(crop_hash s8-dogfood-scroll-resize.png '1200x772+0+28')
H_TOP=$(crop_hash s8-dogfood-scroll-top.png '1200x772+0+28')
[ "$H_TOP" != "$H_RESIZE" ] || fail "scroll view did not refresh after resize"
EXITED=0
for _a in 1 2 3; do
  focus_win "$WIN" >/dev/null 2>&1 || continue
  send_key q; sleep 0.5
  shotq s8-dogfood-scroll-exit.png
  if [ "$(crop_hash s8-dogfood-scroll-exit.png '1200x772+0+28')" != "$H_RESIZE" ]; then EXITED=1; break; fi
done
[ "$EXITED" = 1 ] || fail "q did not exit scroll view after resize"
FRESH_OK=0
for _a in 1 2 3 4; do
  focus_win "$WIN" >/dev/null 2>&1 || true
  prefix_key bracketleft
  sleep 0.5
  for _g in 1 2 3; do send_key g; sleep 0.2; done
  sleep 0.3
  shotq s8-dogfood-scroll-fresh.png
  H_FRESH=$(crop_hash s8-dogfood-scroll-fresh.png '1200x772+0+28')
  [ "$H_FRESH" != "$(crop_hash s8-dogfood-scroll-exit.png '1200x772+0+28')" ] && { FRESH_OK=1; break; }
  send_key q; sleep 0.3
done
[ "$FRESH_OK" = 1 ] || fail "fresh scroll view did not open"
[ "$H_FRESH" = "$H_RESIZE" ] || fail "refreshed scroll view differs from a fresh 100-col snapshot"
EXITED=0
for _a in 1 2 3; do
  focus_win "$WIN" >/dev/null 2>&1 || continue
  send_key q; sleep 0.4
  shotq s8-dogfood-scroll-exit2.png
  if [ "$(crop_hash s8-dogfood-scroll-exit2.png '1200x772+0+28')" != "$H_FRESH" ]; then EXITED=1; break; fi
done
[ "$EXITED" = 1 ] || fail "q did not exit fresh scroll view"
ctl pane-resize --pane 0 --cols 80 --rows 20 >/dev/null || fail "pane-resize 80"
wait_world '[p["cols"] for p in w["panes"] if p["id"]==0] == [80]' || fail "pane 0 not restored to 80 cols"
sleep 0.6
[ "$(snap_md5 0)" = "$SNAP4" ] || fail "scroll/resize keys leaked to the pty"
echo "scroll view refreshed in place after 80->100 cols; matches fresh entry; pane unchanged"
# search 137 -> results -> jump into scroll view -> q
SEARCH_OK=0
for _a in 1 2 3 4; do
  focus_win "$WIN" >/dev/null 2>&1 || true
  prefix_key slash
  sleep 0.4
  type_text '137'
  sleep 0.2
  send_key Return
  sleep 0.9
  shotq s8-dogfood-search.png
  if ! cmp -s shots/s8-dogfood-plain.png shots/s8-dogfood-search.png; then SEARCH_OK=1; break; fi
  send_key Escape; sleep 0.3
done
[ "$SEARCH_OK" = 1 ] || fail "search overlay did not render results"
send_key Return
sleep 0.8
shot s8-dogfood-search-jump.png
send_key q
sleep 0.5
[ "$(snap_md5 0)" = "$SNAP4" ] || fail "search keys leaked to the pty"
echo "search results + jump screenshot written; pane unchanged"
step_end 4

step_begin 5 "block journal filter: Ctrl+B g -> '/' + dogfood -> narrowed; Esc clears (overlay stays), Esc closes"
# Stop the `sleep 30` from step 4 so pane 0 is back at the fish prompt.
ctl send --pane 0 $'\x03' >/dev/null 2>&1 || true
sleep 0.4
ctl wait --pane 0 --idle 400 --timeout 3000 >/dev/null || true
ctl focus --pane 0 >/dev/null 2>&1 || true
ctl send-line --pane 0 'clear' >/dev/null || fail "send-line clear"
sleep 0.3
ctl send-line --pane 0 'echo DOGFOOD-BLOCK-8' >/dev/null || fail "send-line DOGFOOD-BLOCK-8"
ctl wait --pane 0 --contains 'DOGFOOD-BLOCK-8' --timeout 6000 >/dev/null || fail "DOGFOOD-BLOCK-8 not on screen"
BID=$(wait_for_block 'echo DOGFOOD-BLOCK-8' 0 8000) || fail "no finished block for echo DOGFOOD-BLOCK-8"
echo "block id: $BID"
ctl wait --pane 0 --idle 350 --timeout 3000 >/dev/null || true
sleep 0.4
SNAP5=$(snap_md5 0)
FILT_OK=0
for _a in 1 2 3 4; do
  focus_win "$WIN" >/dev/null 2>&1 || true
  prefix_key g
  sleep 0.8
  shotq s8-dogfood-blocks.png
  focus_win "$WIN" >/dev/null 2>&1 || continue
  send_key slash
  sleep 0.3
  focus_win "$WIN" >/dev/null 2>&1 || continue
  type_text 'dogfood'
  sleep 0.6
  shotq s8-dogfood-blocks-filter.png
  if ! cmp -s shots/s8-dogfood-blocks.png shots/s8-dogfood-blocks-filter.png; then FILT_OK=1; break; fi
  send_key Escape; sleep 0.3; send_key Escape; sleep 0.3
done
[ "$FILT_OK" = 1 ] || fail "block journal filter did not narrow the list"
send_key Escape
sleep 0.6
shot s8-dogfood-blocks-cleared.png
H_ALL=$(crop_hash s8-dogfood-blocks.png '1000x450+100+250')
H_CLR=$(crop_hash s8-dogfood-blocks-cleared.png '1000x450+100+250')
[ "$H_ALL" = "$H_CLR" ] || fail "Esc did not clear the filter back to the full list"
send_key Escape
sleep 0.5
shot s8-dogfood-blocks-closed.png
! cmp -s shots/s8-dogfood-blocks-closed.png shots/s8-dogfood-blocks.png || fail "Esc did not close blocks overlay"
[ "$(snap_md5 0)" = "$SNAP5" ] || fail "blocks/filter keys leaked to the pty"
echo "filter narrowed list, Esc cleared filter (stayed open), Esc closed; pane unchanged"
step_end 5

step_begin 6 "split (Ctrl+B n): new pane 1 fully visible inside the 1200x800 window (camera centered)"
shot s8-dogfood-presplit.png
focus_win "$WIN" >/dev/null 2>&1 || true
prefix_key n
wait_world 'len(w["panes"]) == 2' || fail "Ctrl+B n did not create pane 1"
PANE1_OK=0
for _i in $(seq 1 50); do
  OUT=$(wjson | python3 -c '
import json,sys
w=json.load(sys.stdin); c=w["camera"]
ps=[p for p in w["panes"] if p["id"]==1]
if len(w["panes"])!=2 or not ps: print("no pane 1"); sys.exit(1)
p=ps[0]; z=c["zoom"]; cw=round(8*z); ch=round(16*z)
x=round((p["x"]-c["x"])*cw); top=round(28+(p["y"]-c["y"])*ch)
right=x+p["cols"]*cw; bottom=top+(p["rows"]+1)*ch
ok = abs(z-1.0)<1e-3 and x>=0 and right<=1200 and top>=28 and bottom<=800 and c["x"]>1.0
print("pane1 body=%dx%d at x=%d top=%d right=%d bottom=%d; cam=(%.2f,%.2f,%.2f) ok=%s" % (
    p["cols"], p["rows"], x, top, right, bottom, c["x"], c["y"], z, ok))
sys.exit(0 if ok else 1)
' 2>/dev/null) && { PANE1_OK=1; break; }
  sleep 0.15
done
echo "$OUT"
[ "$PANE1_OK" = 1 ] || fail "new pane 1 not fully visible after split (camera not adjusted)"
sleep 0.5
shot s8-dogfood-split.png
! cmp -s shots/s8-dogfood-presplit.png shots/s8-dogfood-split.png || fail "split screenshot did not change"
echo "new pane visible inside window after split"
step_end 6

step_begin 7 "logs + summary"
if [ -s "$TMP/win.log" ]; then echo "--- win.log:"; cat "$TMP/win.log"; fi
if grep -Eiq "panic|tadterm: daemon error" "$TMP/win.log" "$TMP/tadd.log" 2>/dev/null; then
  echo "--- tadd.log:"; cat "$TMP/tadd.log"
  fail "errors found in logs"
fi
TOTAL_MS=$(( $(date +%s%3N) - TOTAL_T0 ))
echo
echo "== dogfood S8 timings =="
for t in "${TIMINGS[@]}"; do echo "  $t"; done
echo "  total script: ${TOTAL_MS} ms"
echo
echo "shots: $(ls shots/s8-dogfood-*.png | wc -l) files (shots/s8-dogfood-*.png)"
step_end 7

echo "DOGFOOD_S8 OK"
