#!/usr/bin/env bash
# vttest_corpus.sh — S4 part A: VT parity corpus.
#
# Part 1 (always): deterministic replay corpus in crates/tadd-vt/tests/corpus/*
#   (.vt byte streams + .expected screen/attr/link dumps, fed whole and
#   byte-by-byte). Run through `cargo test -p tadd-vt --test vt_tests replay_corpus`.
# Part 2 (when vttest can be fetched/built): real upstream vttest driven through
#   the live tadd daemon via `taddctl new --argv vttest` + `send-line` +
#   `snapshot`. Scenarios: main menu, cursor-movement box, screen-features SGR
#   page (verified via frame cell attrs), VT102 insert-mode/delete-char page.
#   vttest is built in the cache dir ($TADD_CACHE_DIR or ~/.cache/tadd), never
#   inside the repo. If the network is unavailable and no cached binary exists,
#   part 2 is reported as skipped honestly (replay corpus still proves VT regress).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TADD="${TADD_BIN:-$ROOT/target/debug/tadd}"
CTL="${TADDCTL_BIN:-$ROOT/target/debug/taddctl}"
CACHE="${TADD_CACHE_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/tadd}"
VT_BIN="$CACHE/vttest"

if [[ ! -x "$TADD" || ! -x "$CTL" ]]; then
  echo "vttest_corpus: build first: cargo build -p tadd -p taddctl" >&2
  exit 1
fi

cd "$ROOT"

echo "[1] replay corpus (crates/tadd-vt/tests/corpus)"
cargo test -q -p tadd-vt --test vt_tests replay_corpus 2>&1 | tail -3
echo "replay corpus: OK"

# ---------------------------------------------------------------------------
# Build/fetch vttest in cache (never in the repo)
# ---------------------------------------------------------------------------
fetch_vttest() {
  if [[ -x "$VT_BIN" ]]; then
    echo "using cached vttest: $VT_BIN"
    return 0
  fi
  mkdir -p "$CACHE"
  local tgz="$CACHE/vttest.tar.gz"
  local src=""
  echo "fetching vttest source (invisible-island.net) into $CACHE"
  if ! curl -fsSL --max-time 60 -o "$tgz" "https://invisible-island.net/datafiles/release/vttest.tar.gz"; then
    if ! curl -fsSL --max-time 60 -o "$tgz" \
      "https://raw.githubusercontent.com/ThomasDickey/vttest-snapshots/master/vttest.tar.gz"; then
      return 1
    fi
  fi
  src="$(mktemp -d "$CACHE/vttest-src.XXXXXX")"
  tar xzf "$tgz" -C "$src"
  local dir
  dir="$(find "$src" -maxdepth 1 -mindepth 1 -type d | head -1)"
  [[ -n "$dir" ]] || return 1
  (cd "$dir" && ./configure >/dev/null 2>&1 && make -j4 >/dev/null 2>&1) || return 1
  [[ -x "$dir/vttest" ]] || return 1
  cp "$dir/vttest" "$VT_BIN"
  rm -rf "$src"
  echo "built vttest: $VT_BIN ($("$VT_BIN" --version 2>/dev/null | head -1 || true))"
  return 0
}

if ! fetch_vttest; then
  echo "VTTEST UNAVAILABLE: could not fetch/build vttest (network or toolchain missing)"
  echo "VTTEST_CORPUS OK (replay corpus only; vttest part skipped)"
  exit 0
fi

TMP="$(mktemp -d /tmp/tadd-vttest.XXXXXX)"
SOCK="$TMP/tadd.sock"
DAEMON_PID=""
cleanup() {
  if [[ -n "$DAEMON_PID" ]] && kill -0 "$DAEMON_PID" 2>/dev/null; then
    kill "$DAEMON_PID" 2>/dev/null || true
    wait "$DAEMON_PID" 2>/dev/null || true
  fi
  rm -rf "$TMP"
}
trap cleanup EXIT

fail() {
  echo "VTTEST_CORPUS FAIL: $*" >&2
  echo "--- daemon stderr ---" >&2
  tail -30 "$TMP/daemon.err" >&2 2>/dev/null || true
  echo "--- last snapshot ---" >&2
  "$CTL" --sock "$SOCK" --session "${CUR_SESSION:-vtmenu}" snapshot >&2 2>/dev/null || true
  exit 1
}

ctl() { "$CTL" --sock "$SOCK" "$@"; }
snap() { "$CTL" --sock "$SOCK" --session "$1" snapshot; }

# wait_for SESSION NEEDLE [TRIES]
wait_for() {
  local s="$1" needle="$2" tries="${3:-80}"
  CUR_SESSION="$s"
  for _ in $(seq 1 "$tries"); do
    if snap "$s" 2>/dev/null | grep -qF -- "$needle"; then
      return 0
    fi
    sleep 0.1
  done
  return 1
}

new_vt_session() {
  local name="$1"
  CUR_SESSION="$name"
  ctl new --name "$name" --argv "$VT_BIN" --cols 80 --rows 24 >/dev/null
  wait_for "$name" "Enter choice number" || fail "$name: vttest main menu never appeared"
}

echo "[2] start daemon and vttest sessions"
"$TADD" --socket "$SOCK" --state "$TMP/world.json" --shell /bin/sh --cols 80 --rows 24 --no-main \
  >"$TMP/daemon.out" 2>"$TMP/daemon.err" &
DAEMON_PID=$!
for _ in $(seq 1 100); do [[ -S "$SOCK" ]] && break; sleep 0.05; done
[[ -S "$SOCK" ]] || fail "socket did not appear"

# --- Scenario A: main menu ---------------------------------------------------
echo "[3] scenario A: main menu"
new_vt_session vtmenu
MAIN="$(snap vtmenu)"
grep -qF "VT100 test program" <<<"$MAIN" || fail "main menu: no banner"
grep -qF "Choose test type:" <<<"$MAIN" || fail "main menu: no prompt"
grep -qF "Test of cursor movements" <<<"$MAIN" || fail "main menu: no cursor test entry"
grep -qF "Test of screen features" <<<"$MAIN" || fail "main menu: no screen test entry"
echo "main menu banner + entries: OK"

# --- Scenario B: cursor movement box ----------------------------------------
echo "[4] scenario B: cursor movement box (menu 1)"
ctl --session vtmenu send-line 1 >/dev/null
wait_for vtmenu "The screen should be cleared" 100 || fail "cursor test screen missing"
BOX="$(snap vtmenu)"
LINE0="$(sed -n 1p <<<"$BOX")"
LINE1="$(sed -n 2p <<<"$BOX")"
[[ "$LINE0" == "********************************************************************************" ]] \
  || fail "cursor box: top row is not 80 '*': [$LINE0]"
[[ "$LINE1" == "*+"*"+*" ]] || fail "cursor box: row 2 border missing: [$LINE1]"
grep -qF "unbroken bor-" <<<"$BOX" || fail "cursor box: centred text missing"
grep -qF "middle" <<<"$BOX" && grep -qF "Push <RETURN>" <<<"$BOX" \
  || fail "cursor box: prompt text missing"
echo "cursor movement box: OK"

# --- Scenario C: screen features menu -> SGR page ---------------------------
echo "[5] scenario C: screen features (menu 2) -> SGR rendition page"
new_vt_session vtsgr
ctl --session vtsgr send-line 2 >/dev/null
# The screen-features test has ~12 pages before the SGR pattern; page through
# them with RETURNs until the SGR table shows up.
FOUND_SGR=0
CUR_SESSION=vtsgr
for _ in $(seq 1 30); do
  if snap vtsgr | grep -qF "vanilla" && snap vtsgr | grep -qF "negative"; then
    FOUND_SGR=1
    break
  fi
  ctl --session vtsgr send-line "" >/dev/null
  sleep 0.2
done
[[ "$FOUND_SGR" == 1 ]] || fail "SGR page never appeared (paged 30 times)"
SGR="$(snap vtsgr)"
grep -qF "Graphic rendition test pattern" <<<"$SGR" || fail "SGR: heading missing"
grep -qF "underline blink" <<<"$SGR" || fail "SGR: combo text missing"
grep -qF "negative" <<<"$SGR" || fail "SGR: reverse text missing"
# Verify the cells actually carry the attributes (frame.cells[].a bits:
# 1 bold, 8 underline, 16 blink, 32 reverse).
ATTRS="$(ctl --session vtsgr --json snapshot | jq -r '.frame.cells[].a')"
for bit in 1 8 16 32 57; do
  if ! python3 -c '
import sys
bit = int(sys.argv[1])
vals = [int(x) for x in sys.stdin.read().split()]
sys.exit(0 if any((v & bit) == bit for v in vals) else 1)
' "$bit" <<<"$ATTRS"; then
    fail "SGR: no cell with attribute bits $bit in frame"
  fi
done
echo "screen features SGR page (text + attrs bold/underline/blink/reverse): OK"

# --- Scenario D: VT102 insert mode / delete char ----------------------------
echo "[6] scenario D: VT102 insert/delete (menu 8)"
new_vt_session vt102
ctl --session vt102 send-line 8 >/dev/null
wait_for vt102 "Screen accordion test" 100 || fail "VT102 insert/delete line page missing"
# The accordion test has a second holdit page ("Top line: A's...").
INS_OK=0
for _ in $(seq 1 6); do
  snap vt102 | grep -qF "Test of 'Insert Mode'" && { INS_OK=1; break; }
  ctl --session vt102 send-line "" >/dev/null
  sleep 0.25
done
[[ "$INS_OK" == 1 ]] || fail "VT102 insert mode page missing"
INS="$(snap vt102)"
ROW0="$(sed -n 1p <<<"$INS")"
[[ "$ROW0" == A*B ]] || fail "insert mode: top row should start A end B: [$ROW0]"
[[ ${#ROW0} -eq 80 ]] || fail "insert mode: top row length ${#ROW0} != 80"
MID="${ROW0:1:78}"
[[ "$MID" =~ ^\*+$ ]] \
  || fail "insert mode: middle is not all '*': [$MID]"
ctl --session vt102 send-line "" >/dev/null
wait_for vt102 "Delete Character" 100 || fail "VT102 delete char page missing"
DEL="$(snap vt102)"
DEL0="$(sed -n 1p <<<"$DEL")"
[[ "$DEL0" == "AB" ]] || fail "delete char: top row should be AB, got [$DEL0]"
echo "VT102 insert mode / delete character: OK"

echo "VTTEST_CORPUS OK"
