#!/usr/bin/env bash
# S4 client performance measurements:
#   1. headless Rust probes (release): full 200x60 frame render, row-damage
#      re-render after one changed cell, full 1200x800 canvas render;
#   2. live daemon roundtrip: `taddctl send-line 'echo ...'` -> visible in
#      snapshot (`taddctl wait --contains`), N=20, median / max in ms.
# Prints `PERF ...` lines; docs/PERF-TADD.md records the numbers.
set -uo pipefail
cd "$(dirname "$0")/.."
N=${N:-20}
TMP=$(mktemp -d /tmp/tadd-perf.XXXXXX)
export TADD_SOCK=$TMP/tadd.sock
export TADD_STATE=$TMP/world.json
DAD_PID=""
cleanup() {
  [ -n "$DAD_PID" ] && kill "$DAD_PID" 2>/dev/null
  wait 2>/dev/null
  rm -rf "$TMP"
}
trap cleanup EXIT
fail() { echo "PERF FAIL: $1"; exit 1; }

echo "== headless render probes (release) =="
cargo test -q -p tadterm --release --test perf_render -- --nocapture --test-threads=1 2>&1 \
  | grep -oE 'PERF .*' || fail "perf_render test failed"

echo "== live daemon latency: send-line -> visible in snapshot (N=$N) =="
cargo build -q -p tadd -p taddctl || fail "cargo build tadd/taddctl"
[ -x target/debug/tadd ] || fail "target/debug/tadd missing"
[ -x target/debug/taddctl ] || fail "target/debug/taddctl missing"
target/debug/tadd --shell /bin/sh --cols 80 --rows 24 --state "$TADD_STATE" >"$TMP/tadd.log" 2>&1 &
DAD_PID=$!
for i in $(seq 1 50); do [ -S "$TADD_SOCK" ] && break; sleep 0.1; done
[ -S "$TADD_SOCK" ] || fail "daemon socket not created"
sleep 0.6
target/debug/taddctl wait --pane 0 --idle 300 --timeout 4000 >/dev/null || true

SAMPLES="$TMP/lat.txt"
: > "$SAMPLES"
for i in $(seq 1 "$N"); do
  EXPECT=$((100 + 7 * i))
  T0=$(date +%s%N)
  target/debug/taddctl send-line --pane 0 "echo \$(( 100 + 7*$i ))" >/dev/null || fail "send-line $i"
  target/debug/taddctl wait --pane 0 --contains "$EXPECT" --timeout 5000 >/dev/null || fail "wait $EXPECT failed"
  T1=$(date +%s%N)
  echo $(( (T1 - T0) / 1000 )) >> "$SAMPLES"
done
python3 - "$SAMPLES" "$N" <<'PY'
import sys
vals = sorted(int(x) / 1000.0 for x in open(sys.argv[1]) if x.strip())
n = len(vals)
if not n:
    print("PERF live_latency_median_ms=NaN live_latency_max_ms=NaN n=0")
    sys.exit(1)
med = vals[n // 2] if n % 2 else (vals[n // 2 - 1] + vals[n // 2]) / 2.0
print("PERF live_latency_median_ms=%.2f live_latency_max_ms=%.2f live_latency_min_ms=%.2f n=%d" % (med, vals[-1], vals[0], n))
PY
echo "PERF DONE"
