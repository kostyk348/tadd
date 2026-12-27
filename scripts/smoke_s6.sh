#!/usr/bin/env bash
# smoke_s6.sh — S6 part A: reflow on resize (live daemon + fish).
#   [1] fish prints a long wrapped line -> snapshot/search find all words
#   [2] `taddctl pane-resize --cols 20 --rows 24` (narrow): text re-wraps,
#       words survive, search still finds both ends
#   [3] `taddctl pane-resize --cols 80 --rows 24` (wide again): text is
#       re-joined into the original logical line
#   [4] live cursor follows the last word across narrow/wide resizes
#   [5] `cargo test -p tadd-vt fuzz_s6`
#   [6] `bash scripts/budget_s6.sh` -> BUDGETS OK
#   [7] quick regression: smoke_s5 -> SMOKE_S5 OK
# Prints `SMOKE_S6 OK`.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TADD="$ROOT/target/debug/tadd"
CTL="$ROOT/target/debug/taddctl"
FISH="$(command -v fish || true)"

if [[ ! -x "$TADD" || ! -x "$CTL" ]]; then
  echo "smoke_s6: build first: cargo build -p tadd -p taddctl" >&2
  exit 1
fi
if [[ -z "$FISH" ]]; then
  echo "smoke_s6: fish not found" >&2
  exit 1
fi

cd "$ROOT"
TMP="$(mktemp -d /tmp/tadd-s6.XXXXXX)"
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
  echo "SMOKE_S6 FAIL: $*" >&2
  echo "--- daemon stderr ---" >&2
  cat "$TMP/daemon.err" >&2 2>/dev/null || true
  echo "--- snapshot ---" >&2
  ctl snapshot >&2 2>/dev/null || true
  exit 1
}

wait_contains() {
  local needle="$1" tries="${2:-100}"
  for _ in $(seq 1 "$tries"); do
    if ctl snapshot 2>/dev/null | grep -qF -- "$needle"; then
      return 0
    fi
    sleep 0.1
  done
  return 1
}

echo "[0] start daemon (--shell $FISH)"
"$TADD" --socket "$SOCK" --state "$STATE" --shell "$FISH" --cols 80 --rows 24 \
  >"$TMP/daemon.out" 2>"$TMP/daemon.err" &
DAEMON_PID=$!
for _ in $(seq 1 100); do [[ -S "$SOCK" ]] && break; sleep 0.05; done
[[ -S "$SOCK" ]] || fail "socket $SOCK did not appear"
ctl wait --idle 700 --timeout 10000 >/dev/null || fail "fish prompt never settled"

PHRASE="S6START alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa quebec S6END"
# `S6''END` is fish string concatenation: the echoed command line never contains
# the contiguous marker, only the printed output does.
CMD_PHRASE="S6START alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa quebec S6''END"

echo "[1] long wrapped line in fish: snapshot + search"
ctl send-line "printf '%s\\n' '$CMD_PHRASE'" >/dev/null
wait_contains "S6END" 100 || fail "long line output did not appear"
sleep 0.2

json_snap >"$TMP/snap.json"
python3 - "$TMP/snap.json" "$PHRASE" <<'PY' || fail "wide snapshot check failed"
import json, sys
want = "".join(sys.argv[2].split())
d = json.load(open(sys.argv[1]))
f = d["frame"]
cols, rows = f["cols"], f["rows"]
assert (cols, rows) == (80, 24), f"frame is {cols}x{rows}"
cells = f["cells"]
lines = []
for r in range(rows):
    row = "".join(cells[r * cols + c]["ch"] for c in range(cols)
                  if not (cells[r * cols + c]["a"] & (1 << 9)))
    lines.append(row.rstrip())
assert all(len(l) <= cols for l in lines), "row wider than cols"
joined = "".join("".join(lines).split())
assert want in joined, f"phrase missing after wide print: {joined!r}"
assert len(lines[0]) > 60 or max(len(l) for l in lines) > 60, "expected the long line to be wrapped over rows"
long_rows = [i for i, l in enumerate(lines) if "S6START" in l or "S6END" in l]
assert len(long_rows) >= 2, f"expected >=2 wrapped rows, got {long_rows}: {lines[:5]}"
print(f"wide 80x24: phrase preserved over rows {long_rows[:2]}, max row len {max(len(l) for l in lines)}: OK")
PY
ctl search S6END | grep -q "S6END" || fail "search did not find S6END after wide print"
ctl search S6START | grep -q "S6START" || fail "search did not find S6START after wide print"
echo "search S6START/S6END after wide print: OK"

echo "[2] pane-resize narrow 80 -> 20"
ctl pane-resize --pane 0 --cols 20 --rows 24 >/dev/null
sleep 0.5
json_snap >"$TMP/snap.json"
python3 - "$TMP/snap.json" "$PHRASE" <<'PY' || fail "narrow snapshot check failed"
import json, sys
want = "".join(sys.argv[2].split())
d = json.load(open(sys.argv[1]))
f = d["frame"]
cols, rows = f["cols"], f["rows"]
assert (cols, rows) == (20, 24), f"frame is {cols}x{rows}"
cells = f["cells"]
lines = []
for r in range(rows):
    row = "".join(cells[r * cols + c]["ch"] for c in range(cols)
                  if not (cells[r * cols + c]["a"] & (1 << 9)))
    lines.append(row.rstrip())
assert all(len(l) <= cols for l in lines), f"row wider than {cols}: {[len(l) for l in lines if len(l) > cols]}"
joined = "".join("".join(lines).split())
assert want in joined, f"phrase lost after narrow: {joined!r}"
row_s = [i for i, l in enumerate(lines) if l.startswith("S6START")]
row_e = [i for i, l in enumerate(lines) if "S6END" in l]
assert row_s and row_e, f"endpoints missing: {lines}"
row_s = row_s[-1]
row_e = row_e[-1]
assert row_e - row_s >= 2, f"expected re-wrap over more rows: S6START row {row_s}, S6END row {row_e}"
assert all(len(l) <= 20 for l in lines)
print(f"narrow 20x24: phrase re-wrapped over rows {row_s}..{row_e}: OK")
PY
ctl search S6END | grep -q "S6END" || fail "search did not find S6END after narrow"
ctl search S6START | grep -q "S6START" || fail "search did not find S6START after narrow"
echo "search S6START/S6END after narrow: OK"

echo "[3] pane-resize wide again 20 -> 80"
ctl pane-resize --pane 0 --cols 80 --rows 24 >/dev/null
sleep 0.5
json_snap >"$TMP/snap.json"
python3 - "$TMP/snap.json" "$PHRASE" <<'PY' || fail "wide-again snapshot check failed"
import json, sys
want = "".join(sys.argv[2].split())
d = json.load(open(sys.argv[1]))
f = d["frame"]
cols, rows = f["cols"], f["rows"]
assert (cols, rows) == (80, 24), f"frame is {cols}x{rows}"
cells = f["cells"]
lines = []
for r in range(rows):
    row = "".join(cells[r * cols + c]["ch"] for c in range(cols)
                  if not (cells[r * cols + c]["a"] & (1 << 9)))
    lines.append(row.rstrip())
joined = "".join("".join(lines).split())
assert want in joined, f"phrase lost after wide again: {joined!r}"
row_s = [i for i, l in enumerate(lines) if l.startswith("S6START")]
row_e = [i for i, l in enumerate(lines) if "S6END" in l]
assert row_s and row_e, f"endpoints missing: {lines[:6]}"
row_s = row_s[-1]
row_e = row_e[-1]
# Wide re-join: "S6END" moved back onto the row right after (or same as) S6START.
assert row_e - row_s <= 1, f"expected re-joined lines, S6START row {row_s} S6END row {row_e}"
print(f"wide 80x24 again: phrase re-joined into rows {row_s}..{row_e}: OK")
PY
ctl search S6END | grep -q "S6END" || fail "search did not find S6END after wide again"
echo "search S6END after wide again: OK"

echo "[4] live cursor follows the last word across narrow/wide resizes"
# 87 chars: at both 80 and 20 columns the last 7 chars "CURWORD" stay on one
# row (87 % 80 == 7, 87 % 20 == 7), so the cursor lands right after it.
CURPHRASE="CURSTART alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo xx CURWORD"
ctl send-line "stty -echo; printf '%s' '$CURPHRASE'; sleep 2.5; printf '\\n'; stty echo" >/dev/null

check_cursor() { # expected_cols
  local exp_cols="$1" tag="$2"
  json_snap >"$TMP/snap.json"
  python3 - "$TMP/snap.json" "$exp_cols" "$tag" "$CURPHRASE" <<'PY' || fail "cursor check failed ($tag)"
import json, sys
d = json.load(open(sys.argv[1]))
exp_cols = int(sys.argv[2]); tag = sys.argv[3]
want = "".join(sys.argv[4].split())
f = d["frame"]
cols, rows = f["cols"], f["rows"]
assert cols == exp_cols, f"{tag}: frame cols {cols} != {exp_cols}"
cells = f["cells"]
lines = []
for r in range(rows):
    row = "".join(cells[r * cols + c]["ch"] for c in range(cols)
                  if not (cells[r * cols + c]["a"] & (1 << 9)))
    lines.append(row.rstrip())
joined = "".join("".join(lines).split())
assert want in joined, f"{tag}: CURPHRASE lost: {joined!r}"
# find the row that holds the tail of the long line (ends with CURWORD)
cand = [i for i, l in enumerate(lines) if l.endswith("CURWORD")]
assert cand, f"{tag}: no row ending with CURWORD: {lines}"
row = cand[-1]
# cursor must be on that row, right after CURWORD (or on the last cell with
# pending wrap if the row is exactly full).
erow, ecol = f["cursor"]
text = lines[row]
end = len(text)
expected_col = cols - 1 if end >= cols else end
assert erow == row, f"{tag}: cursor row {erow} != CURWORD row {row}; lines={lines[:10]}"
assert ecol == expected_col, f"{tag}: cursor col {ecol} != expected {expected_col} (row {row} text {text!r}, cols {cols})"
assert ecol == 7, f"{tag}: expected cursor right after CURWORD (col 7), got col {ecol}"
print(f"{tag}: cursor on CURWORD row {row} col {ecol} (cols={cols}): OK")
PY
}

sleep 0.5
check_cursor 80 "wide-before"
ctl pane-resize --pane 0 --cols 20 --rows 24 >/dev/null
sleep 0.4
check_cursor 20 "narrow-20"
ctl pane-resize --pane 0 --cols 80 --rows 24 >/dev/null
sleep 0.4
check_cursor 80 "wide-after"
# let the sleep finish and the prompt come back
sleep 1.6
ctl wait --idle 500 --timeout 5000 >/dev/null || fail "prompt did not return after cursor test"

echo "[5] cargo test -p tadd-vt fuzz_s6"
cargo test -q -p tadd-vt --test fuzz_s6 >"$TMP/fuzz.out" 2>&1 || { tail -30 "$TMP/fuzz.out" >&2; fail "fuzz_s6 failed"; }
grep -q "test result: ok" "$TMP/fuzz.out" || { cat "$TMP/fuzz.out" >&2; fail "fuzz_s6 did not pass"; }
echo "fuzz_s6: OK"

echo "[6] budget_s6.sh"
bash "$ROOT/scripts/budget_s6.sh" >"$TMP/budget.out" 2>&1 || { tail -30 "$TMP/budget.out" >&2; fail "budget_s6 failed"; }
grep -q "^BUDGETS OK$" "$TMP/budget.out" || { cat "$TMP/budget.out" >&2; fail "BUDGETS OK marker missing"; }
grep -E "^(frame_build|render_damage|canvas|reflow_narrow|memory_estimate)" "$TMP/budget.out" || true
echo "budget_s6: OK"

echo "[7] quick regression: smoke_s5"
bash "$ROOT/scripts/smoke_s5.sh" >"$TMP/s5.out" 2>&1 || { tail -40 "$TMP/s5.out" >&2; fail "smoke_s5 failed"; }
grep -q "^SMOKE_S5 OK$" "$TMP/s5.out" || { tail -30 "$TMP/s5.out" >&2; fail "SMOKE_S5 OK marker missing"; }
echo "smoke_s5: OK"

echo "SMOKE_S6 OK"
