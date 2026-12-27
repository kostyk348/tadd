#!/usr/bin/env bash
# Dogfood S6 — scripted "human work day" over a real tadd daemon (fish +
# shell/tadd.fish) and a live tadterm window on DISPLAY=:0.
#
# Scenario: git status / ls, `seq 1 200` into scrollback + scroll view + search,
# long wrapped compile-like output, block journal (Ctrl+B g) + block card, split
# + pane resize via taddctl (reflow tolerated old-or-new: asserts text is kept,
# not exact wrapping), broadcast cluster, bookmark, OSC 8 link click through a
# fake opener (TADD_OPEN_CMD=scripts/fake_open.sh), live-screen drag select +
# `y` copy (xclip), undelete, cold restart with scrollback.
#
# Measures step timings, checks stderr logs, prints a summary and `DOGFOOD OK`.
# Honest limits are recorded in docs/DOGFOOD.md.
set -uo pipefail
cd "$(dirname "$0")/.."
ROOT=$PWD
export DISPLAY=:0
TMP=$(mktemp -d /tmp/tadd-dogfood-s6.XXXXXX)
export TADD_SOCK=$TMP/tadd.sock
export TADD_STATE=$TMP/world.json
export XDG_CONFIG_HOME=$TMP/xdg
export TADD_OPEN_CMD="$ROOT/scripts/fake_open.sh"
export FAKE_OPEN_LOG=$TMP/fake_open.log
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
  echo "DOGFOOD FAIL: $1"
  echo "--- win.log:"; cat "$TMP/win.log" 2>/dev/null || true
  echo "--- tadd.log:"; cat "$TMP/tadd.log" 2>/dev/null || true
  exit 1
}
ctl() { target/debug/taddctl "$@"; }
wjson() { ctl world --json; }
# ---- timings ----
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
# ---- window helpers (same patterns as scripts/e2e_s5.sh) ----
# Cinnamon steals X focus from the winit window; always activate + verify with
# getwindowfocus, never trust a bare xdotool key/click.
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
# Client-pixel center of pane cell (row, col); default font 16 -> cell 8x16,
# HUD 28 px, zoom 1, camera (0,0) — the same layout e2e_s5 relies on.
cell_px() { # pane row col -> "x y"
  wjson | python3 -c '
import json,sys
pid,r,c=map(int,sys.argv[1:4])
w=json.load(sys.stdin)
p=[x for x in w["panes"] if x["id"]==pid][0]
print(p["x"]*8 + c*8 + 4, 28 + (p["y"]+1)*16 + r*16 + 8)
' "$1" "$2" "$3"
}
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
# ---- block journal helpers (same as scripts/e2e_s3.sh) ----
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
elif mode=="count":
    print(sum(1 for b in bs if (b.get("cmd") or "").strip()==cmd and not b.get("running",False) and b.get("exit_code")==code))
' "$1" x "$2" "$3" 2>/dev/null
}
block_id_for() { ctl blocks --limit 200 --json 2>/dev/null | py_blocks id "$1" "${2:-0}"; }
wait_for_block() { # cmd exit timeout_ms -> newest matching completed id
  local cmd=$1 code=${2:-0} end=$(( $(date +%s%3N) + ${3:-8000} )) id=""
  while [ "$(date +%s%3N)" -lt "$end" ]; do
    id=$(block_id_for "$cmd" "$code")
    [ -n "$id" ] && { echo "$id"; return 0; }
    sleep 0.15
  done
  return 1
}
# Move the blocks overlay selection from its default (newest non-empty command)
# down to block id $1, using `j` presses derived from the daemon's journal.
nav_to_block() {
  local tid=$1 n
  n=$(ctl blocks --limit 200 --json 2>/dev/null | python3 -c '
import json,sys
tid=sys.argv[1]
j=json.load(sys.stdin)
bs=j.get("blocks", j) if isinstance(j, dict) else j
sel=0
for i,b in enumerate(bs):
    if (b.get("cmd") or "").strip():
        sel=i; break
idx=None
for i,b in enumerate(bs):
    if b.get("id")==tid:
        idx=i; break
if idx is None: sys.exit(2)
print(idx-sel)
' "$tid") || fail "cannot locate block $tid in blocks.list"
  [ "$n" -ge 0 ] || fail "block $tid is above the default selection ($n)"
  local k=0
  while [ "$k" -lt "$n" ]; do
    send_key j
    sleep 0.12
    k=$((k + 1))
  done
  sleep 0.3
}
snap_md5() { ctl snapshot --pane "${1:-0}" | md5sum | cut -d' ' -f1; }

which xclip >/dev/null 2>&1 || fail "xclip not found in PATH (needed for clipboard test)"
which xdotool >/dev/null 2>&1 || fail "xdotool not found in PATH"
which import >/dev/null 2>&1 || fail "ImageMagick import not found in PATH"
which fish >/dev/null 2>&1 || fail "fish not found in PATH"
[ -x target/debug/tadd ] || fail "target/debug/tadd missing (cargo build first)"
[ -x target/debug/taddctl ] || fail "target/debug/taddctl missing (cargo build first)"
[ -x target/debug/tadterm ] || fail "target/debug/tadterm missing (cargo build first)"
[ -x scripts/fake_open.sh ] || fail "scripts/fake_open.sh not executable"
[ -f shell/tadd.fish ] || fail "shell/tadd.fish missing"
mkdir -p "$XDG_CONFIG_HOME/fish"
printf 'source %s/shell/tadd.fish\n' "$ROOT" > "$XDG_CONFIG_HOME/fish/config.fish"

step_begin 1 "daemon (fish + shell/tadd.fish, 80x20) + live window (calm)"
target/debug/tadd --shell /bin/fish --cwd "$ROOT" --cols 80 --rows 20 --state "$TADD_STATE" >"$TMP/tadd.log" 2>&1 &
DAD_PID=$!
for i in $(seq 1 50); do [ -S "$TADD_SOCK" ] && break; sleep 0.1; done
[ -S "$TADD_SOCK" ] || fail "no socket"
sleep 0.8
ctl wait --pane 0 --idle 400 --timeout 5000 >/dev/null || true
target/debug/tadterm --theme calm >"$TMP/win.log" 2>&1 &
WIN_PID=$!
for i in $(seq 1 60); do WIN=$(DISPLAY=:0 xdotool search --name 'tadterm' 2>/dev/null | head -1); [ -n "$WIN" ] && break; sleep 0.1; done
[ -n "$WIN" ] || fail "window not found"
sleep 1.5
focus_win "$WIN" || fail "cannot focus window"
echo "window $WIN, x11 focus $(DISPLAY=:0 xdotool getwindowfocus)"
ctl world | head -4
step_end 1

step_begin 2 "git status / ls in the pane"
ctl send-line --pane 0 'clear; git status --short | head -5; ls' >/dev/null || fail "send-line git status/ls"
ctl wait --pane 0 --contains "Cargo.toml" --timeout 6000 >/dev/null || fail "ls output (Cargo.toml) not in pane 0"
ctl wait --pane 0 --idle 350 --timeout 3000 >/dev/null || true
sleep 0.4
ctl snapshot --pane 0 | grep -q "Cargo.toml" || fail "Cargo.toml not in snapshot"
shot s6-dogfood-git-ls.png
echo "git status/ls rendered ($(ctl snapshot --pane 0 | wc -l) screen lines)"
step_end 2

step_begin 3 "seq 1 200 -> scrollback; Ctrl+B [ scroll view + g top; Ctrl+B / search 137 + jump"
ctl send-line --pane 0 'clear; seq 1 200' >/dev/null || fail "send-line seq 1 200"
ctl wait --pane 0 --contains "200" --timeout 6000 >/dev/null || fail "seq 200 not on screen"
ctl wait --pane 0 --contains "137" --scrollback --timeout 4000 >/dev/null || fail "137 not in scrollback"
ctl wait --pane 0 --idle 350 --timeout 3000 >/dev/null || true
sleep 0.4
ctl search 137 --pane 0 --limit 5 | grep -q "137" || fail "ctl search 137 found nothing"
SNAP3=$(snap_md5 0)
focus_win "$WIN" >/dev/null 2>&1 || true
shotq s6-dogfood-plain.png
# (a) scroll view: Ctrl+B [ ; g (top). Retry because Cinnamon may steal focus.
SCROLL_OK=0
for _a in 1 2 3 4; do
  focus_win "$WIN" >/dev/null 2>&1 || true
  prefix_key bracketleft
  sleep 0.5
  send_key g
  sleep 0.5
  shotq s6-dogfood-scroll-top.png
  if ! cmp -s shots/s6-dogfood-plain.png shots/s6-dogfood-scroll-top.png; then SCROLL_OK=1; break; fi
  send_key q; sleep 0.3; send_key Escape; sleep 0.3
done
[ "$SCROLL_OK" = 1 ] || fail "scroll view (Ctrl+B [ ; g) did not change the screen"
send_key q; sleep 0.5
# `q` is the scroll-view exit key; no extra Esc (it would reach the pty).
[ "$(snap_md5 0)" = "$SNAP3" ] || fail "scroll view keys leaked to the pty"
echo "scroll view top screenshot differs from plain screen; pane unchanged"
# (b) search overlay: Ctrl+B / ; type 137 ; Enter (results) ; Enter (jump) ; q
SEARCH_OK=0
for _a in 1 2 3 4; do
  focus_win "$WIN" >/dev/null 2>&1 || true
  prefix_key slash
  sleep 0.4
  type_text '137'
  sleep 0.2
  send_key Return
  sleep 0.9
  shotq s6-dogfood-search.png
  if ! cmp -s shots/s6-dogfood-plain.png shots/s6-dogfood-search.png; then SEARCH_OK=1; break; fi
  send_key Escape; sleep 0.3
done
[ "$SEARCH_OK" = 1 ] || fail "search overlay did not render results"
send_key Return; sleep 0.8
shot s6-dogfood-search-jump.png
# Enter jumped into the scroll view on the match; `q` leaves it.
send_key q; sleep 0.5
[ "$(snap_md5 0)" = "$SNAP3" ] || fail "search keys leaked to the pty"
echo "search results + jump screenshots written; pane unchanged"
step_end 3

step_begin 4 "long wrapped compile-like output (80 cols)"
LONG_CMD='clear; for i in (seq 1 14); echo "COMPILE-WARN crates/tadd-vt/src/lib.rs:$i:9: warning: unused variable cursor_pos in function reflow_line_impl while wrapping across a narrow terminal width straight_text TAIL-WRAP-$i END-WRAP"; end'
ctl send-line --pane 0 "$LONG_CMD" >/dev/null || fail "send-line compile-like output"
ctl wait --pane 0 --contains "END-WRAP" --scrollback --timeout 6000 >/dev/null || fail "END-WRAP not in pane 0"
ctl wait --pane 0 --idle 400 --timeout 3000 >/dev/null || true
sleep 0.4
SB=$(ctl snapshot --pane 0 --scrollback)
echo "$SB" | grep -q "COMPILE-WARN" || fail "COMPILE-WARN marker missing"
echo "$SB" | grep -q "TAIL-WRAP-14" || fail "TAIL-WRAP-14 marker missing"
echo "$SB" | grep -q "END-WRAP" || fail "END-WRAP marker missing"
shot s6-dogfood-compile.png
echo "compile-like output present: COMPILE-WARN / TAIL-WRAP-14 / END-WRAP"
step_end 4

step_begin 5 "block journal: Ctrl+B g -> navigate to echo DOGFOOD-BLOCK-6 -> Enter -> block card"
ctl send-line --pane 0 'echo DOGFOOD-BLOCK-6' >/dev/null || fail "send-line DOGFOOD-BLOCK-6"
ctl wait --pane 0 --contains "DOGFOOD-BLOCK-6" --timeout 6000 >/dev/null || fail "DOGFOOD-BLOCK-6 not on screen"
BID=$(wait_for_block 'echo DOGFOOD-BLOCK-6' 0 8000) || fail "no finished block for echo DOGFOOD-BLOCK-6"
echo "block id: $BID"
ctl wait --pane 0 --idle 350 --timeout 3000 >/dev/null || true
sleep 0.4
SNAP5=$(snap_md5 0)
CARD_OK=0
for _a in 1 2 3; do
  focus_win "$WIN" >/dev/null 2>&1 || true
  prefix_key g
  sleep 0.8
  shotq s6-dogfood-blocks.png
  nav_to_block "$BID" || true
  send_key Return
  sleep 0.8
  shotq s6-dogfood-card.png
  if [ -s shots/s6-dogfood-blocks.png ] && [ -s shots/s6-dogfood-card.png ] \
     && ! cmp -s shots/s6-dogfood-blocks.png shots/s6-dogfood-card.png; then
    CARD_OK=1
    break
  fi
  send_key Escape; sleep 0.3; send_key Escape; sleep 0.4
done
[ "$CARD_OK" = 1 ] || fail "Ctrl+B g blocks journal / block card did not render"
[ "$(snap_md5 0)" = "$SNAP5" ] || fail "blocks/card keys leaked to the pty"
echo "blocks journal -> card screenshots differ; pane unchanged"
send_key Escape; sleep 0.4
send_key Escape; sleep 0.5
shotq s6-dogfood-after-card.png
step_end 5

step_begin 6 "split pane (taddctl) + pane-resize wider/narrower (text kept, reflow tolerated)"
ctl split --near 0 --dir right >/dev/null || fail "ctl split"
wait_world 'len(w["panes"]) == 2' || fail "split did not create pane 1"
sleep 0.8
shot s6-dogfood-split.png
echo "world after split:"; ctl panes
# Wider: 80 -> 100 columns. Both old (pad/truncate) and new (reflow) semantics
# keep the text: assert the markers are found, not the exact wrapping.
ctl pane-resize --pane 0 --cols 100 --rows 20 >/dev/null || fail "pane-resize 100"
wait_world '[p["cols"] for p in w["panes"] if p["id"]==0] == [100]' || fail "pane 0 not 100 cols"
ctl wait --pane 0 --contains "COMPILE-WARN" --scrollback --timeout 4000 >/dev/null || fail "COMPILE-WARN lost after widening to 100"
ctl wait --pane 0 --contains "END-WRAP" --scrollback --timeout 4000 >/dev/null || fail "END-WRAP lost after widening to 100"
sleep 0.8
shot s6-dogfood-reflow-wide.png
# Narrower: 100 -> 60 columns.
ctl pane-resize --pane 0 --cols 60 --rows 20 >/dev/null || fail "pane-resize 60"
wait_world '[p["cols"] for p in w["panes"] if p["id"]==0] == [60]' || fail "pane 0 not 60 cols"
ctl wait --pane 0 --contains "COMPILE-WARN" --scrollback --timeout 4000 >/dev/null || fail "COMPILE-WARN lost after narrowing to 60"
sleep 0.8
shot s6-dogfood-reflow-narrow.png
SB6=$(ctl snapshot --pane 0 --scrollback)
if echo "$SB6" | grep -q "END-WRAP"; then
  REFLOW_SEM="new (deep token END-WRAP survived narrowing to 60 cols: reflow)"
else
  REFLOW_SEM="old (deep token END-WRAP dropped at 60 cols: truncate/pad semantics)"
fi
echo "resize semantics observed: $REFLOW_SEM"
# Back to the starting geometry.
ctl pane-resize --pane 0 --cols 80 --rows 20 >/dev/null || fail "pane-resize 80"
wait_world '[p["cols"] for p in w["panes"] if p["id"]==0] == [80]' || fail "pane 0 not restored to 80 cols"
ctl wait --pane 0 --contains "COMPILE-WARN" --scrollback --timeout 4000 >/dev/null || fail "COMPILE-WARN lost after restoring to 80"
sleep 0.6
shot s6-dogfood-reflow-restored.png
echo "text kept after 80->100->60->80; shots: s6-dogfood-reflow-{wide,narrow,restored}.png"
step_end 6

step_begin 7 "broadcast cluster: Ctrl+B s toggles broadcast; typed command fans out to both panes"
ctl focus --pane 0 >/dev/null || fail "ctl focus pane 0"
sleep 0.4
BC=""
for _a in 1 2 3; do
  focus_win "$WIN" >/dev/null 2>&1 || true
  prefix_key s
  sleep 0.5
  BC=$(wjson | python3 -c 'import json,sys; print(",".join(str(x) for x in sorted(json.load(sys.stdin).get("broadcast",[]))))')
  [ -n "$BC" ] && break
done
echo "broadcast: [$BC]"
[ "$BC" = "0,1" ] || fail "broadcast should be 0,1, got [$BC]"
FANOUT=0
for attempt in 1 2 3; do
  focus_win "$WIN" >/dev/null 2>&1 || true
  type_text 'echo DD-FANOUT-6'
  send_key Return
  if ctl wait --pane 0 --contains DD-FANOUT-6 --timeout 2500 >/dev/null; then FANOUT=1; break; fi
  ctl send --pane 0 $'\x15' >/dev/null 2>&1 || true
  sleep 0.2
done
[ "$FANOUT" = 1 ] || fail "typed DD-FANOUT-6 not in pane 0"
ctl wait --pane 1 --contains DD-FANOUT-6 --timeout 5000 >/dev/null || fail "DD-FANOUT-6 not in pane 1 (no fanout)"
echo "fanout OK: DD-FANOUT-6 in both panes"
shot s6-dogfood-broadcast.png
prefix_key s
sleep 0.6
BC2=$(wjson | python3 -c 'import json,sys; print(json.load(sys.stdin).get("broadcast",[]))')
echo "broadcast after toggle off: $BC2"
[ "$BC2" = "[]" ] || fail "broadcast should be cleared, got $BC2"
ctl wait --pane 0 --idle 300 --timeout 2000 >/dev/null || true
step_end 7

step_begin 8 "bookmark: Ctrl+B b saves camera; ctl camera moves it; Ctrl+B B jumps back"
prefix_key b
sleep 0.6
BM=$(wjson | python3 -c 'import json,sys; w=json.load(sys.stdin); print(json.dumps(w["bookmarks"][-1]) if w["bookmarks"] else "")')
echo "bookmark: $BM"
[ -n "$BM" ] || fail "no bookmark added"
ctl camera --x 12 --y 7 --zoom 1.25 >/dev/null || fail "ctl camera"
sleep 0.8
CAMC=$(wjson | python3 -c 'import json,sys; c=json.load(sys.stdin)["camera"]; print(round(c["x"],2), round(c["y"],2), round(c["zoom"],2))')
echo "camera moved via ctl: $CAMC"
prefix_key B
sleep 0.9
python3 - "$BM" <<'EOF' || fail "bookmark jump failed"
import json, subprocess, sys
bm = json.loads(sys.argv[1])
out = subprocess.check_output(["target/debug/taddctl", "world", "--json"], text=True)
cam = json.loads(out)["camera"]
ok = abs(cam["x"]-bm["x"]) < 0.01 and abs(cam["y"]-bm["y"]) < 0.01 and abs(cam["zoom"]-bm["zoom"]) < 0.01
print("camera after Ctrl+B B:", cam, "bookmark:", bm, "->", "OK" if ok else "MISMATCH")
sys.exit(0 if ok else 1)
EOF
echo "bookmark jump OK"
step_end 8

step_begin 9 "OSC 8 link click with fake opener (TADD_OPEN_CMD=scripts/fake_open.sh)"
# Make sure the camera is back at the default pose the click coordinates assume.
ctl focus --pane 0 >/dev/null || fail "ctl focus pane 0"
ctl camera --x 0 --y 0 --zoom 1 >/dev/null || fail "ctl camera reset"
sleep 0.9
ctl send-line --pane 0 "clear; printf '\033]8;;https://example.org/dogfood\007DOGFOOD-LINK\033]8;;\007\n'" >/dev/null || fail "send-line OSC8 link"
ctl wait --pane 0 --contains "DOGFOOD-LINK" --timeout 6000 >/dev/null || fail "DOGFOOD-LINK not on screen"
ctl wait --pane 0 --idle 350 --timeout 3000 >/dev/null || true
sleep 0.4
read -r LX LY <<<"$(cell_px 0 0 2)"
echo "clicking link cell (0,2) at window px ($LX,$LY)"
CLICK_OK=0
for _a in 1 2 3 4 5 6; do
  focus_win "$WIN" >/dev/null 2>&1 || true
  rm -f "$FAKE_OPEN_LOG"
  click_px "$LX" "$LY"
  for _i in $(seq 1 12); do
    if [ -s "$FAKE_OPEN_LOG" ] && grep -Fxq 'https://example.org/dogfood' "$FAKE_OPEN_LOG"; then CLICK_OK=1; break; fi
    sleep 0.1
  done
  [ "$CLICK_OK" = 1 ] && break
  sleep 0.3
done
[ "$CLICK_OK" = 1 ] || {
  echo "fake_open log: [$(cat "$FAKE_OPEN_LOG" 2>/dev/null || true)]"
  fail "click on DOGFOOD-LINK did not open https://example.org/dogfood"
}
echo "fake_open log contains https://example.org/dogfood: OK ($(cat "$FAKE_OPEN_LOG"))"
shot s6-dogfood-link-clicked.png
step_end 9

step_begin 10 "live-screen drag select + y copy (xclip readback, no pty leak)"
ctl send-line --pane 0 "clear; printf 'DOGFOOD-COPY\n'" >/dev/null || fail "send-line DOGFOOD-COPY"
ctl wait --pane 0 --contains "DOGFOOD-COPY" --timeout 6000 >/dev/null || fail "DOGFOOD-COPY not on screen"
ctl wait --pane 0 --idle 350 --timeout 3000 >/dev/null || true
sleep 0.4
SNAP10=$(snap_md5 0)
COPY_OK=0
CLIP=""
for _a in 1 2 3 4 5; do
  focus_win "$WIN" >/dev/null 2>&1 || true
  # DOGFOOD-COPY is row 0 cols 0..11 -> drag cell (0,0) to (0,11).
  drag_px 2 50 92 50
  printf '' | xclip -selection clipboard >/dev/null 2>&1 || true
  sleep 0.25
  send_key y
  sleep 0.7
  CLIP=$(clip_read)
  [ "$CLIP" = "DOGFOOD-COPY" ] && { COPY_OK=1; break; }
  send_key Escape
  sleep 0.25
done
echo "clipboard after y: [$CLIP]"
[ "$COPY_OK" = 1 ] || fail "live selection copy mismatch (got [$CLIP], expected DOGFOOD-COPY)"
shot s6-dogfood-live-copied.png
[ "$(snap_md5 0)" = "$SNAP10" ] || fail "live selection copy keys leaked to the pty"
echo "pane 0 unchanged by selection/copy keys: OK"
send_key Escape; sleep 0.4
step_end 10

step_begin 11 "undelete: Ctrl+B x closes focused pane 0; Ctrl+B u restores it"
ctl focus --pane 0 >/dev/null || fail "ctl focus pane 0"
sleep 0.5
CLOSED=0
for _a in 1 2 3; do
  focus_win "$WIN" >/dev/null 2>&1 || true
  prefix_key x
  if wait_world 'len(w["panes"]) == 1'; then CLOSED=1; break; fi
done
[ "$CLOSED" = 1 ] || fail "Ctrl+B x did not close a pane"
echo "after close: $(wjson | python3 -c 'import json,sys; print([p["id"] for p in json.load(sys.stdin)["panes"]])')"
shot s6-dogfood-closed.png
UNDEL=0
for _a in 1 2 3; do
  focus_win "$WIN" >/dev/null 2>&1 || true
  prefix_key u
  if wait_world 'len(w["panes"]) == 2 and any(p["id"]==0 and p["alive"] for p in w["panes"])'; then UNDEL=1; break; fi
done
[ "$UNDEL" = 1 ] || fail "Ctrl+B u did not restore pane 0"
echo "after undelete: $(wjson | python3 -c 'import json,sys; print([(p["id"],p["alive"]) for p in json.load(sys.stdin)["panes"]])')"
sleep 0.8
shot s6-dogfood-undelete.png
ctl wait --pane 0 --idle 400 --timeout 3000 >/dev/null || true
step_end 11

step_begin 12 "cold restart with scrollback (daemon restart from --state + fresh window)"
ctl focus --pane 0 >/dev/null || true
sleep 0.3
ctl send-line --pane 0 "clear; echo COLD-PERSIST-6" >/dev/null || fail "send-line COLD-PERSIST-6"
ctl wait --pane 0 --contains "COLD-PERSIST-6" --timeout 6000 >/dev/null || fail "COLD-PERSIST-6 not on screen"
ctl wait --pane 0 --idle 350 --timeout 3000 >/dev/null || true
sleep 0.4
kill "$WIN_PID" 2>/dev/null; WIN_PID=""; WIN=""
kill "$DAD_PID" 2>/dev/null; DAD_PID=""
wait 2>/dev/null
sleep 0.8
# Fresh daemon from the saved state (scrollback is restored from --state).
target/debug/tadd --shell /bin/fish --cwd "$ROOT" --cols 80 --rows 20 --state "$TADD_STATE" >>"$TMP/tadd.log" 2>&1 &
DAD_PID=$!
for i in $(seq 1 50); do [ -S "$TADD_SOCK" ] && break; sleep 0.1; done
[ -S "$TADD_SOCK" ] || fail "no socket after cold restart"
sleep 0.9
ctl wait --pane 0 --idle 400 --timeout 5000 >/dev/null || true
ctl snapshot --pane 0 --scrollback | grep -q "COLD-PERSIST-6" || fail "COLD-PERSIST-6 lost across cold restart"
ctl search COLD-PERSIST-6 | grep -q "COLD-PERSIST-6" || fail "ctl search COLD-PERSIST-6 after cold restart"
echo "daemon cold restart: scrollback + search still find COLD-PERSIST-6"
# Fresh window: scroll view over the restored scrollback.
target/debug/tadterm --theme calm >"$TMP/win2.log" 2>&1 &
WIN_PID=$!
for i in $(seq 1 60); do WIN=$(DISPLAY=:0 xdotool search --name 'tadterm' 2>/dev/null | head -1); [ -n "$WIN" ] && break; sleep 0.1; done
[ -n "$WIN" ] || fail "window not found after cold restart"
sleep 1.5
focus_win "$WIN" || fail "cannot focus window after cold restart"
shotq s6-dogfood-cold-plain.png
COLD_SCROLL_OK=0
for _a in 1 2 3 4; do
  focus_win "$WIN" >/dev/null 2>&1 || true
  prefix_key bracketleft
  sleep 0.5
  send_key g
  sleep 0.5
  shotq s6-dogfood-cold-scroll.png
  if ! cmp -s shots/s6-dogfood-cold-plain.png shots/s6-dogfood-cold-scroll.png; then COLD_SCROLL_OK=1; break; fi
  send_key q; sleep 0.3; send_key Escape; sleep 0.3
done
[ "$COLD_SCROLL_OK" = 1 ] || fail "scroll view after cold restart did not open"
send_key q; sleep 0.3
echo "fresh window scroll view over restored scrollback: OK"
step_end 12

step_begin 13 "log/stderr check + summary"
LOG_BAD=0
for f in "$TMP/win.log" "$TMP/win2.log" "$TMP/tadd.log"; do
  if [ -s "$f" ]; then
    echo "--- $(basename "$f"):"; cat "$f"
    if grep -Eiq "panic|tadterm: daemon error|tadterm: cannot|softbuffer" "$f"; then LOG_BAD=1; fi
  else
    echo "--- $(basename "$f"): (empty)"
  fi
done
[ "$LOG_BAD" = 0 ] || fail "errors found in logs (see above)"
TOTAL_MS=$(( $(date +%s%3N) - TOTAL_T0 ))
echo
echo "== dogfood timings =="
for t in "${TIMINGS[@]}"; do echo "  $t"; done
echo "  total script: ${TOTAL_MS} ms"
echo
echo "shots: $(ls shots/s6-dogfood-*.png | wc -l) files (shots/s6-dogfood-*.png)"
step_end 13

echo "DOGFOOD OK"
