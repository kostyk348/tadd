#!/usr/bin/env bash
# smoke_s3.sh — S3 part A: OSC 133 command-block journal in the daemon,
# blocks.list / block.get RPC, taddctl blocks/block, shell integration
# (fish with and without native mark-prompt, bash, zsh) and the honest
# fallback when the shell emits no markers (no A -> no journal entry).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TADD="$ROOT/target/debug/tadd"
CTL="$ROOT/target/debug/taddctl"
FISH_BIN="$(command -v fish || true)"
BASH_BIN="$(command -v bash || true)"
ZSH_BIN="$(command -v zsh || true)"

if [[ ! -x "$TADD" || ! -x "$CTL" ]]; then
  echo "smoke_s3: build first: cargo build -p tadd -p taddctl" >&2
  exit 1
fi

cd "$ROOT"
TMP="$(mktemp -d /tmp/tadd-s3.XXXXXX)"
SOCK="$TMP/tadd.sock"
STATE="$TMP/world.json"
DAEMON_PID=""

cleanup() {
  if [[ -n "$DAEMON_PID" ]] && kill -0 "$DAEMON_PID" 2>/dev/null; then
    kill "$DAEMON_PID" 2>/dev/null || true
    wait "$DAEMON_PID" 2>/dev/null || true
  fi
  rm -rf "$TMP"
}
trap cleanup EXIT

ctl() { "$CTL" --sock "$SOCK" "$@"; }
sctl() {
  local s="$1"
  shift
  "$CTL" --sock "$SOCK" --session "$s" "$@"
}

fail() {
  echo "SMOKE_S3 FAIL: $*" >&2
  echo "--- daemon stderr ---" >&2
  cat "$TMP/daemon.err" >&2 2>/dev/null || true
  echo "--- blocks (all sessions) ---" >&2
  for s in main fish bashs zshs fishfb plain; do
    echo "[$s]" >&2
    ctl --session "$s" blocks --json >&2 2>/dev/null || true
  done
  exit 1
}

start_daemon() {
  HOME="$TMP/home" XDG_CONFIG_HOME="$TMP/home/.config" \
    "$TADD" --socket "$SOCK" --state "$STATE" --shell /bin/sh --cols 80 --rows 24 \
    >"$TMP/daemon.out" 2>>"$TMP/daemon.err" &
  DAEMON_PID=$!
  for _ in $(seq 1 100); do [[ -S "$SOCK" ]] && break; sleep 0.05; done
  [[ -S "$SOCK" ]] || fail "socket $SOCK did not appear"
  sleep 0.25
}

stop_daemon() {
  kill "$DAEMON_PID" 2>/dev/null || true
  for _ in $(seq 1 100); do
    kill -0 "$DAEMON_PID" 2>/dev/null || break
    sleep 0.05
  done
  if kill -0 "$DAEMON_PID" 2>/dev/null; then fail "daemon did not exit on SIGTERM"; fi
  wait "$DAEMON_PID" 2>/dev/null || true
  DAEMON_PID=""
}

# Poll until the session has at least one block (the prompt was drawn).
wait_prompt_block() {
  local s="$1"
  for _ in $(seq 1 120); do
    if sctl "$s" blocks --json 2>/dev/null \
      | jq -e '(.total // 0) >= 1 and (.blocks | length) >= 1' >/dev/null 2>&1; then
      return 0
    fi
    sleep 0.05
  done
  return 1
}

# Poll until a finished block with the given command is in the journal.
wait_block_finished() {
  local s="$1" cmd="$2"
  for _ in $(seq 1 120); do
    if sctl "$s" blocks --json 2>/dev/null \
      | jq -e --arg c "$cmd" \
        '.blocks | any(.cmd == $c and (.running | not))' >/dev/null 2>&1; then
      return 0
    fi
    sleep 0.05
  done
  return 1
}

block_id_for_cmd() {
  local s="$1" cmd="$2"
  sctl "$s" blocks --json \
    | jq -r --arg c "$cmd" \
      '.blocks[] | select(.cmd == $c and (.running | not)) | .id' \
    | head -1
}

echo "[0] shell integration scripts present and syntactically valid"
[[ -f shell/tadd.fish && -f shell/tadd.bash && -f shell/tadd.zsh ]] \
  || fail "missing shell/tadd.{fish,bash,zsh}"
fish -n shell/tadd.fish || fail "fish -n shell/tadd.fish failed"
bash -n shell/tadd.bash || fail "bash -n shell/tadd.bash failed"
if [[ -n "$ZSH_BIN" ]]; then
  "$ZSH_BIN" -n shell/tadd.zsh || fail "zsh -n shell/tadd.zsh failed"
fi
echo "syntax OK: shell/tadd.fish, shell/tadd.bash${ZSH_BIN:+, shell/tadd.zsh}"

echo "[1] start daemon (isolated HOME $TMP/home)"
mkdir -p "$TMP/home/.config"
start_daemon

if [[ -z "$FISH_BIN" ]]; then
  fail "fish not installed"
fi

echo "[2] fish 4.x session with shell/tadd.fish: echo HELLO-S3 -> block exit 0"
# fish 4.x has native OSC 133 mark-prompt; tadd.fish detects it and stays out
# of the way (no duplicate markers). Still source it explicitly via --argv.
ctl new --name fish --shell "$FISH_BIN" \
  --argv "$FISH_BIN -C 'source $ROOT/shell/tadd.fish'" >/dev/null \
  || fail "cannot create fish session"
wait_prompt_block fish || fail "fish prompt block did not appear"
sctl fish send-line --pane 0 'echo HELLO-S3'
sctl fish wait --pane 0 --contains HELLO-S3 --timeout 6000 >/dev/null \
  || fail "fish pane did not print HELLO-S3"
wait_block_finished fish 'echo HELLO-S3' || fail "block for echo HELLO-S3 did not finish"

ECHO_ID="$(block_id_for_cmd fish 'echo HELLO-S3')"
[[ "$ECHO_ID" =~ ^p0-b[0-9]+$ ]] || fail "bad block id: '$ECHO_ID'"
BLOCKS_JSON="$(sctl fish blocks --json)"
echo "$BLOCKS_JSON" | jq -c '{total, blocks: [.blocks[] | {id, pane, cmd, exit_code, duration_ms, running, output_lines}]}'
echo "$BLOCKS_JSON" | jq -e --arg id "$ECHO_ID" '
    (.blocks[] | select(.id == $id)) as $b
    | $b.cmd == "echo HELLO-S3"
      and $b.pane == 0
      and $b.exit_code == 0
      and ($b.duration_ms | type) == "number"
      and $b.running == false
      and $b.output_lines >= 1
  ' >/dev/null || fail "echo block fields wrong: $BLOCKS_JSON"

DETAIL_JSON="$(sctl fish block "$ECHO_ID" --json)"
echo "$DETAIL_JSON" | jq -e --arg id "$ECHO_ID" '
    .id == $id
    and .cmd == "echo HELLO-S3"
    and .exit_code == 0
    and (.duration_ms | type) == "number"
    and .running == false
    and (.output | contains("HELLO-S3"))
  ' >/dev/null || fail "block.get detail wrong: $DETAIL_JSON"

DETAIL_TXT="$(sctl fish block "$ECHO_ID")"
echo "$DETAIL_TXT" | grep -Fxq "id: $ECHO_ID" || fail "block text missing id"
echo "$DETAIL_TXT" | grep -Fxq "cmd: echo HELLO-S3" || fail "block text missing cmd"
echo "$DETAIL_TXT" | grep -Fxq "exit: 0" || fail "block text missing exit: 0"
echo "$DETAIL_TXT" | grep -q '^duration_ms: [0-9][0-9]*$' || fail "block text missing duration_ms"
echo "$DETAIL_TXT" | grep -q 'HELLO-S3' || fail "block text output missing HELLO-S3"

TABLE_OUT="$(sctl fish blocks)"
echo "$TABLE_OUT"
echo "$TABLE_OUT" | grep -Eq "^${ECHO_ID}[[:space:]]+0[[:space:]]+0[[:space:]]+[0-9]+ms[[:space:]]+echo HELLO-S3$" \
  || fail "blocks table row wrong: $TABLE_OUT"
echo "echo block: $ECHO_ID exit=0 duration_ms=$(echo "$DETAIL_JSON" | jq -r .duration_ms) output has HELLO-S3"

echo "[3] second command false -> block exit 1"
sctl fish send-line --pane 0 'false'
wait_block_finished fish 'false' || fail "block for false did not finish"
FALSE_ID="$(block_id_for_cmd fish 'false')"
[[ -n "$FALSE_ID" && "$FALSE_ID" != "$ECHO_ID" ]] || fail "bad false block id: '$FALSE_ID'"
FALSE_JSON="$(sctl fish block "$FALSE_ID" --json)"
echo "$FALSE_JSON" | jq -e '
    .cmd == "false" and .exit_code == 1 and .running == false
    and (.duration_ms | type) == "number"
  ' >/dev/null || fail "false block wrong: $FALSE_JSON"
echo "false block: $FALSE_ID exit=1 duration_ms=$(echo "$FALSE_JSON" | jq -r .duration_ms)"

echo "[4] blocks filters: --pane, --limit, newest first, error paths"
LIM_JSON="$(sctl fish blocks --pane 0 --limit 1 --json)"
echo "$LIM_JSON" | jq -e '(.blocks | length) == 1 and .total >= 2' >/dev/null \
  || fail "blocks --pane 0 --limit 1 wrong: $LIM_JSON"
NEWEST_ID="$(echo "$LIM_JSON" | jq -r '.blocks[0].id')"
ALL_JSON="$(sctl fish blocks --json)"
echo "$ALL_JSON" | jq -e --arg n "$NEWEST_ID" '.blocks[0].id == $n' >/dev/null \
  || fail "blocks are not newest first"
if sctl fish block no-such-block >/dev/null 2>"$TMP/err_block"; then
  fail "block.get with unknown id succeeded"
fi
grep -q 'no such block: no-such-block' "$TMP/err_block" \
  || fail "unexpected block.get error: $(cat "$TMP/err_block")"
if sctl fish block >/dev/null 2>&1; then fail "block without id succeeded"; fi
if sctl fish blocks --pane 42 >/dev/null 2>&1; then fail "blocks --pane 42 succeeded"; fi
if ctl --session nope blocks >/dev/null 2>&1; then fail "blocks on unknown session succeeded"; fi
echo "filters/errors OK: newest first, --limit 1, no such block/ pane/ session rejected"

echo "[5] S2 features still work in the fish session: split + search"
P1="$(sctl fish split --near 0 --dir right)"
[[ "$P1" == "1" ]] || fail "split returned pane '$P1'"
[[ "$(sctl fish --json world | jq -r '.panes | length')" == "2" ]] || fail "split did not add a pane"
SEARCH_OUT="$(sctl fish search HELLO-S3)"
echo "$SEARCH_OUT"
echo "$SEARCH_OUT" | grep -q 'HELLO-S3' || fail "search HELLO-S3 did not find output"
echo "split pane 1 OK; search found HELLO-S3"

echo "[6] bash integration: source shell/tadd.bash -> echo BASH-S3 + false"
if [[ -n "$BASH_BIN" ]]; then
  printf 'source %s/shell/tadd.bash\n' "$ROOT" > "$TMP/bashrc"
  ctl new --name bashs --shell "$BASH_BIN" \
    --argv "$BASH_BIN --noprofile --rcfile $TMP/bashrc -i" >/dev/null \
    || fail "cannot create bash session"
  wait_prompt_block bashs || fail "bash prompt block did not appear"
  sctl bashs send-line --pane 0 'echo BASH-S3'
  wait_block_finished bashs 'echo BASH-S3' || fail "bash block for echo BASH-S3 missing"
  BID="$(block_id_for_cmd bashs 'echo BASH-S3')"
  sctl bashs block "$BID" --json | jq -e '
      .cmd == "echo BASH-S3" and .exit_code == 0
      and (.output | contains("BASH-S3"))
    ' >/dev/null || fail "bash echo block wrong"
  sctl bashs send-line --pane 0 'false'
  wait_block_finished bashs 'false' || fail "bash block for false missing"
  FBID="$(block_id_for_cmd bashs 'false')"
  sctl bashs block "$FBID" --json | jq -e '.exit_code == 1' >/dev/null \
    || fail "bash false block exit code not 1"
  echo "bash blocks OK: $BID (exit 0, output BASH-S3), $FBID (exit 1)"
fi

echo "[7] zsh integration: source shell/tadd.zsh -> echo ZSH-S3"
if [[ -n "$ZSH_BIN" ]]; then
  printf 'source %s/shell/tadd.zsh\n' "$ROOT" > "$TMP/home/.zshrc"
  ctl new --name zshs --shell "$ZSH_BIN" --argv "$ZSH_BIN -i" >/dev/null \
    || fail "cannot create zsh session"
  wait_prompt_block zshs || fail "zsh prompt block did not appear"
  sctl zshs send-line --pane 0 'echo ZSH-S3'
  wait_block_finished zshs 'echo ZSH-S3' || fail "zsh block for echo ZSH-S3 missing"
  ZID="$(block_id_for_cmd zshs 'echo ZSH-S3')"
  sctl zshs block "$ZID" --json | jq -e '
      .cmd == "echo ZSH-S3" and .exit_code == 0
      and (.output | contains("ZSH-S3"))
    ' >/dev/null || fail "zsh echo block wrong"
  echo "zsh block OK: $ZID (exit 0, output ZSH-S3)"
fi

echo "[8] fish fallback hooks (mark-prompt disabled) via shell/tadd.fish"
ctl new --name fishfb --shell "$FISH_BIN" \
  --argv "$FISH_BIN --features=no-mark-prompt -C 'source $ROOT/shell/tadd.fish'" >/dev/null \
  || fail "cannot create fish fallback session"
wait_prompt_block fishfb || fail "fish fallback prompt block did not appear"
sctl fishfb send-line --pane 0 'echo FISHFB-42'
wait_block_finished fishfb 'echo FISHFB-42' || fail "fish fallback block missing"
FID="$(block_id_for_cmd fishfb 'echo FISHFB-42')"
sctl fishfb block "$FID" --json | jq -e '
    .cmd == "echo FISHFB-42" and .exit_code == 0
    and (.output | contains("FISHFB-42"))
  ' >/dev/null || fail "fish fallback block wrong"
echo "fish fallback hooks OK: $FID (B;cmd payload picked up, exit 0)"

echo "[9] fallback without markers: /bin/sh has no A -> no journal entries"
ctl new --name plain --shell /bin/sh >/dev/null || fail "cannot create plain session"
sctl plain send-line --pane 0 'echo PLAIN-S3'
sctl plain wait --pane 0 --contains PLAIN-S3 --timeout 6000 >/dev/null \
  || fail "plain sh pane did not print PLAIN-S3"
sleep 0.25
PLAIN_JSON="$(sctl plain blocks --json)"
echo "$PLAIN_JSON"
echo "$PLAIN_JSON" | jq -e '.total == 0 and (.blocks | length) == 0' >/dev/null \
  || fail "plain sh unexpectedly produced blocks: $PLAIN_JSON"
echo "plain /bin/sh: PLAIN-S3 ran, blocks total=0 (honest fallback: no OSC 133 markers)"

echo "[10] stop daemon via SIGTERM"
stop_daemon
[[ ! -e "$SOCK" ]] || fail "socket file left behind"
cat "$TMP/daemon.err"

echo "SMOKE_S3 OK"
