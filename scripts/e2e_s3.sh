#!/usr/bin/env bash
# E2E S3: command blocks journal, block card, rerun/explain/fix with the
# external AI provider (TADD_AI_CMD=scripts/fake_ai.sh).
# Runs a live tadterm window on DISPLAY=:0 against a real tadd daemon with a
# fish shell sourcing shell/tadd.fish.
set -uo pipefail
cd "$(dirname "$0")/.."
ROOT=$PWD
TMP=$(mktemp -d /tmp/tadd-e2e-s3.XXXXXX)
export TADD_SOCK=$TMP/tadd.sock
export TADD_STATE=$TMP/world.json
export XDG_CONFIG_HOME=$TMP/xdg
DAD_PID=""
WIN_PID=""
cleanup() {
  [ -n "$WIN_PID" ] && kill "$WIN_PID" 2>/dev/null
  [ -n "$DAD_PID" ] && kill "$DAD_PID" 2>/dev/null
  wait 2>/dev/null
  rm -rf "$TMP"
}
trap cleanup EXIT
fail() { echo "E2E-S3 FAIL: $1"; exit 1; }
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
prefix_key() { send_key ctrl+b; sleep 0.25; send_key "$1"; sleep 0.55; }
shot() { DISPLAY=:0 import -window "$WIN" "shots/$1" || fail "import $1"; ls -l "shots/$1"; }

# JSON helpers over `taddctl blocks --json` (accepts BlocksResult or bare array).
py_blocks() {
  python3 -c '
import json,sys
mode=sys.argv[1]; waste=sys.argv[2]; cmd=sys.argv[3]; code=int(sys.argv[4])
j=json.load(sys.stdin)
bs=j.get("blocks", j) if isinstance(j, dict) else j
if mode=="id":
    for b in bs:
        if (b.get("cmd") or "").strip()==cmd and not b.get("running",False) and b.get("exit_code")==code:
            print(b["id"]); break
elif mode=="count":
    print(sum(1 for b in bs if (b.get("cmd") or "").strip()==cmd and not b.get("running",False) and b.get("exit_code")==code))
' "$1" "$2" "$3" "$4" 2>/dev/null
}
block_id_for() { ctl blocks --limit 200 --json 2>/dev/null | py_blocks id x "$1" "${2:-0}"; }
count_blocks() { ctl blocks --limit 200 --json 2>/dev/null | py_blocks count x "$1" "${2:-0}"; }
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

echo "[1] daemon with fish + shell/tadd.fish integration; run echo HELLO-S3"
[ -f shell/tadd.fish ] || fail "shell/tadd.fish missing"
[ -x scripts/fake_ai.sh ] || fail "scripts/fake_ai.sh missing/not executable"
mkdir -p "$XDG_CONFIG_HOME/fish"
printf 'source %s/shell/tadd.fish\n' "$ROOT" > "$XDG_CONFIG_HOME/fish/config.fish"
target/debug/tadd --shell /bin/fish --cols 80 --rows 20 --state "$TADD_STATE" >"$TMP/tadd.log" 2>&1 &
DAD_PID=$!
for i in $(seq 1 50); do [ -S "$TADD_SOCK" ] && break; sleep 0.1; done
[ -S "$TADD_SOCK" ] || fail "no socket"
sleep 0.8
ctl wait --pane 0 --idle 400 --timeout 5000 >/dev/null || true
ctl send-line --pane 0 'echo HELLO-S3' >/dev/null || fail "send-line failed"
ctl wait --pane 0 --contains HELLO-S3 --timeout 6000 >/dev/null || fail "HELLO-S3 not on screen"
BID=$(wait_for_block 'echo HELLO-S3' 0 8000) || {
  echo "--- blocks:"; ctl blocks || true
  echo "--- tadd.log:"; cat "$TMP/tadd.log"
  fail "no finished block for echo HELLO-S3"
}
echo "block id: $BID"
SNAP_IDLE=$(ctl snapshot --pane 0 | md5sum | cut -d' ' -f1)
DETAIL=$(ctl block "$BID" --json 2>/dev/null) || fail "ctl block $BID failed"
printf '%s' "$DETAIL" | python3 -c '
import json,sys
d=json.load(sys.stdin)
info=d.get("info", d)
cmd=info.get("cmd",""); out=d.get("output","")
exitc=info.get("exit_code"); dur=info.get("duration_ms")
print("block detail: cmd=%r exit=%r dur_ms=%r output_has_HELLO-S3=%s" % (cmd, exitc, dur, "HELLO-S3" in out))
ok = cmd.strip()=="echo HELLO-S3" and exitc==0 and dur is not None and "HELLO-S3" in out
sys.exit(0 if ok else 1)
' || fail "block detail mismatch"

echo "[2] live window (calm) with TADD_AI_CMD=scripts/fake_ai.sh"
TADD_AI_CMD="$ROOT/scripts/fake_ai.sh" DISPLAY=:0 target/debug/tadterm --theme calm >"$TMP/win.log" 2>&1 &
WIN_PID=$!
for i in $(seq 1 60); do WIN=$(DISPLAY=:0 xdotool search --name 'tadterm' 2>/dev/null | head -1); [ -n "$WIN" ] && break; sleep 0.1; done
[ -n "$WIN" ] || fail "window not found"
sleep 1.5
focus_win "$WIN" || fail "cannot focus window"
echo "window $WIN, x11 focus $(DISPLAY=:0 xdotool getwindowfocus)"

echo "[3] Ctrl+B g -> blocks journal; Enter -> block card ($BID)"
prefix_key g
sleep 0.8
shot s3-blocks.png
nav_to_block "$BID"
send_key Return
sleep 0.8
shot s3-card.png
SNAP_CARD=$(ctl snapshot --pane 0 | md5sum | cut -d' ' -f1)
[ "$SNAP_CARD" = "$SNAP_IDLE" ] || fail "blocks/card keys leaked to the pty"

echo "[4] e -> AI-EXPLAINED overlay; Esc -> back to block card"
send_key e
sleep 0.9
shot s3-ai-explain.png
SNAP_AI=$(ctl snapshot --pane 0 | md5sum | cut -d' ' -f1)
[ "$SNAP_AI" = "$SNAP_IDLE" ] || fail "explain overlay leaked keys to the pty"
cmp -s shots/s3-card.png shots/s3-ai-explain.png && fail "explain overlay did not change the screen"
send_key Escape
sleep 0.5
shot s3-card-back.png

echo "[5] f -> fix answer; Enter -> executes echo AIFIX-42 in the pane"
send_key f
sleep 0.9
shot s3-ai-fix.png
cmp -s shots/s3-ai-explain.png shots/s3-ai-fix.png && fail "fix overlay did not change the screen"
send_key Return
sleep 0.6
ctl wait --pane 0 --contains AIFIX-42 --timeout 6000 >/dev/null || {
  echo "--- pane 0:"; ctl snapshot --pane 0 | tail -12
  echo "--- win.log:"; cat "$TMP/win.log"
  fail "AIFIX-42 was not executed in the pane"
}
FID=$(wait_for_block 'echo AIFIX-42' 0 6000) || fail "no block for echo AIFIX-42"
echo "fix block: $FID"
shot s3-after-fix.png

echo "[6] r -> rerun original echo HELLO-S3 from the card"
BEFORE_COUNT=$(count_blocks 'echo HELLO-S3' 0)
echo "HELLO-S3 completed blocks before rerun: $BEFORE_COUNT"
[ "$BEFORE_COUNT" -ge 1 ] || fail "expected at least one HELLO-S3 block before rerun"
prefix_key g
sleep 0.8
shot s3-blocks-after-fix.png
nav_to_block "$BID"
send_key Return
sleep 0.7
send_key r
sleep 0.7
RERUN=0
end=$(( $(date +%s%3N) + 8000 ))
while [ "$(date +%s%3N)" -lt "$end" ]; do
  C=$(count_blocks 'echo HELLO-S3' 0)
  if [ "$C" -ge $((BEFORE_COUNT + 1)) ]; then RERUN=$C; break; fi
  sleep 0.2
done
if [ "$RERUN" -lt $((BEFORE_COUNT + 1)) ]; then
  echo "--- pane 0:"; ctl snapshot --pane 0 | tail -12
  echo "--- blocks:"; ctl blocks || true
  fail "rerun did not execute echo HELLO-S3 again"
fi
echo "HELLO-S3 completed blocks after rerun: $RERUN"
shot s3-rerun.png

echo "[7] stderr check"
if [ -s "$TMP/win.log" ]; then echo "--- win.log:"; cat "$TMP/win.log"; fi
echo "E2E_S3 OK"
