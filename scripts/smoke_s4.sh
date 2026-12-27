#!/usr/bin/env bash
# smoke_s4.sh — S4 part A: VT parity in the live daemon.
#   [1] SGR 4:x underline styles + SGR 9 strike (via printf in a pane, attrs
#       checked in the frame JSON)
#   [2] DECSCUSR cursor shape (printf, frame.cursor_shape)
#   [3] kitty keyboard: push/set/query — reply CSI ? flags u must reach the
#       shell as input bytes (captured with dd + od), flags in frame JSON;
#       then pop restores flags
#   [4] OSC 8 hyperlink_at (unit tests in tadd-vt)
#   [5] vttest + replay corpus (scripts/vttest_corpus.sh)
#   [6] regression: smoke_s0 / smoke_s2 / smoke_s3
# Prints `SMOKE_S4 OK`.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TADD="$ROOT/target/debug/tadd"
CTL="$ROOT/target/debug/taddctl"

if [[ ! -x "$TADD" || ! -x "$CTL" ]]; then
  echo "smoke_s4: build first: cargo build -p tadd -p taddctl" >&2
  exit 1
fi

cd "$ROOT"
TMP="$(mktemp -d /tmp/tadd-s4.XXXXXX)"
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
json_snap() { "$CTL" --sock "$SOCK" --json snapshot; }

fail() {
  echo "SMOKE_S4 FAIL: $*" >&2
  echo "--- daemon stderr ---" >&2
  cat "$TMP/daemon.err" >&2 2>/dev/null || true
  echo "--- snapshot ---" >&2
  ctl snapshot >&2 2>/dev/null || true
  exit 1
}

wait_contains() {
  local needle="$1" tries="${2:-80}"
  for _ in $(seq 1 "$tries"); do
    if ctl snapshot 2>/dev/null | grep -qF -- "$needle"; then
      return 0
    fi
    sleep 0.1
  done
  return 1
}

wait_json() {
  local expr="$1" tries="${2:-60}"
  for _ in $(seq 1 "$tries"); do
    if json_snap 2>/dev/null | jq -e "$expr" >/dev/null 2>&1; then
      return 0
    fi
    sleep 0.1
  done
  return 1
}

echo "[0] start daemon (--shell /bin/bash)"
"$TADD" --socket "$SOCK" --state "$STATE" --shell /bin/bash --cols 80 --rows 24 \
  >"$TMP/daemon.out" 2>"$TMP/daemon.err" &
DAEMON_PID=$!
for _ in $(seq 1 100); do [[ -S "$SOCK" ]] && break; sleep 0.05; done
[[ -S "$SOCK" ]] || fail "socket $SOCK did not appear"
ctl wait --contains '$' --timeout 5000 >/dev/null || fail "no shell prompt"

echo "[1] SGR 4:2/4:3 underline styles + SGR 9 strike"
ctl send-line 'clear; printf "\033[4:2;9mDBLCURL\033[0m \033[4:3mCURL\033[0m\n"' >/dev/null
wait_contains "DBLCURL" || fail "printf SGR output did not appear"
json_snap | python3 -c '
import json, sys
d = json.load(sys.stdin)
f = d["frame"]
cols = f["cols"]
cells = f["cells"]
def row_text(r):
    return "".join(cells[r*cols+c]["ch"] for c in range(cols))
found = False
for r in range(f["rows"]):
    t = row_text(r)
    i = t.find("DBLCURL")
    if i < 0:
        continue
    found = True
    for k, ch in enumerate("DBLCURL"):
        a = cells[r*cols+i+k]["a"]
        style = (a >> 10) & 7
        assert a & 0x08, f"underline missing on {ch} attrs={a:#x}"
        assert a & 0x80, f"strike missing on {ch} attrs={a:#x}"
        # SGR 4:x is stored 0-based internally (4:1 -> 0 single, 4:2 -> 1 double, 4:3 -> 2 curly).
        assert style == 1, f"double underline style expected on {ch}, got {style} attrs={a:#x}"
    j = t.find(" CURL")
    j = j + 1 if j >= 0 else -1
    assert j >= 0
    a = cells[r*cols+j]["a"]
    assert a & 0x08, "underline missing on CURL"
    assert (a & 0x80) == 0, "strike leaked onto CURL"
    assert ((a >> 10) & 7) == 2, f"curly underline expected on CURL, got {(a>>10)&7} attrs={a:#x}"
    break
assert found, "row containing DBLCURL not found"
print("SGR 4:2 + 9 (double + strike) and 4:3 (curly, no strike): OK")
' || fail "SGR underline/strike attributes wrong"

echo "[2] DECSCUSR cursor shape (printf \\033[N q)"
for pair in "5:5" "3:3" "2:2" "0:0"; do
  want="${pair#*:}"
  code="${pair%%:*}"
  if [[ "$code" == "0" ]]; then
    ctl send-line 'printf "\033[ q"' >/dev/null
  else
    ctl send-line "printf '\\033[${code} q'" >/dev/null
  fi
  wait_json ".frame.cursor_shape == $want" || \
    fail "DECSCUSR $code: cursor_shape != $want ($(json_snap | jq -c '.frame.cursor_shape'))"
done
echo "DECSCUSR block/underline/bar/no-param -> 2/3/5/0: OK"

echo "[3] kitty keyboard push/add/query reply as PTY input, then pop"
# CSI >1 u (push 0, set 1), CSI =8;2 u (add 8 -> 9), CSI ? u (query -> ESC [ ? 9 u).
# The terminal reply travels to the PTY master and should land on the shell's
# stdin; dd captures the 5 reply bytes and od prints them as hex.
ctl send-line "stty -echo -icanon min 1 time 0; printf '\\033[>1u\\033[=8;2u\\033[?u'; timeout 3 dd bs=1 count=5 2>/dev/null | od -An -tx1; stty sane" >/dev/null
wait_contains "1b 5b 3f 39 75" 80 || fail "kitty query reply ESC[?9u not seen in input (od std hex)"
wait_json ".frame.kitty_flags == 9" || \
  fail "kitty_flags != 9 after push 1 + add 8 ($(json_snap | jq -c '.frame.kitty_flags'))"
ctl send-line "printf '\\033[<1u'" >/dev/null
wait_json ".frame.kitty_flags == 0" || \
  fail "kitty_flags != 0 after pop ($(json_snap | jq -c '.frame.kitty_flags'))"
echo "kitty push/add/query (reply 1b 5b 3f 39 75) + pop: OK"

echo "[4] OSC 8 hyperlink_at (unit tests)"
OSC_OUT="$(cargo test -q -p tadd-vt --test vt_tests osc8_ 2>&1)"
echo "$OSC_OUT" | grep -q "test result: ok" || { echo "$OSC_OUT" >&2; fail "OSC 8 unit tests failed"; }
echo "$OSC_OUT" | grep -q "0 failed" || fail "OSC 8 unit tests had failures"
echo "OSC 8 hyperlink_at tests (incl. split feeds, scroll, erase): OK"

echo "[5] vttest + replay corpus"
VT_OUT="$TMP/vttest.out"
bash "$ROOT/scripts/vttest_corpus.sh" >"$VT_OUT" 2>&1 || { cat "$VT_OUT" >&2; fail "vttest_corpus.sh failed"; }
tail -n 2 "$VT_OUT"
grep -q "^VTTEST_CORPUS OK" "$VT_OUT" || fail "vttest corpus did not print VTTEST_CORPUS OK"

echo "[6] regressions: smoke_s0, smoke_s2, smoke_s3"
bash "$ROOT/scripts/smoke_s0.sh" >"$TMP/s0.out" 2>&1 || { tail -30 "$TMP/s0.out" >&2; fail "smoke_s0 failed"; }
grep -q "^SMOKE OK$" "$TMP/s0.out" || fail "smoke_s0 marker missing"
echo "smoke_s0: OK"
bash "$ROOT/scripts/smoke_s2.sh" >"$TMP/s2.out" 2>&1 || { tail -30 "$TMP/s2.out" >&2; fail "smoke_s2 failed"; }
grep -q "^SMOKE_S2 OK$" "$TMP/s2.out" || fail "smoke_s2 marker missing"
echo "smoke_s2: OK"
bash "$ROOT/scripts/smoke_s3.sh" >"$TMP/s3.out" 2>&1 || { tail -30 "$TMP/s3.out" >&2; fail "smoke_s3 failed"; }
grep -q "^SMOKE_S3 OK$" "$TMP/s3.out" || fail "smoke_s3 marker missing"
echo "smoke_s3: OK"

echo "SMOKE_S4 OK"
