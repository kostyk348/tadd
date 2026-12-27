#!/usr/bin/env bash
# budget_s6.sh — S6 performance budgets (release build).
#   [1] tadd-proto perf_frame: Frame::from_screen_pane 200x60 < 5 ms/frame
#   [2] tadterm perf_render:   row damage < 1 ms, canvas 1200x800 < 5 ms,
#                              full frame 200x60 < 30 ms (generous sanity)
#   [3] tadd-vt perf_reflow:   reflow (200x60 <-> 120x80, 500+ lines) < 100 ms
# Prints the measured numbers and `BUDGETS OK`.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
TMP="$(mktemp -d /tmp/tadd-budget-s6.XXXXXX)"
trap 'rm -rf "$TMP"' EXIT

run_capture() { # name, outfile, cmd...
  local name="$1" out="$2"
  shift 2
  if ! "$@" >"$out" 2>&1; then
    echo "budget_s6: $name failed" >&2
    tail -40 "$out" >&2
    exit 1
  fi
}

echo "[1] tadd-proto perf_frame (release, 200x60)"
run_capture perf_frame "$TMP/frame.out" \
  cargo test --release -q -p tadd-proto --test perf_frame -- --nocapture
grep -E "^PERF_FRAME" "$TMP/frame.out" || { echo "no PERF_FRAME line" >&2; cat "$TMP/frame.out" >&2; exit 1; }

echo "[2] tadterm perf_render (release, 200x60 / 1200x800)"
run_capture perf_render "$TMP/render.out" \
  cargo test --release -q -p tadterm --test perf_render -- --nocapture --test-threads=1
grep -E "^PERF " "$TMP/render.out" || { echo "no PERF lines" >&2; cat "$TMP/render.out" >&2; exit 1; }

echo "[3] tadd-vt perf_reflow (release, 641 scrollback lines)"
run_capture perf_reflow "$TMP/reflow.out" \
  cargo test --release -q -p tadd-vt --test perf_reflow -- --nocapture
grep -E "^PERF_S6" "$TMP/reflow.out" || { echo "no PERF_S6 line" >&2; cat "$TMP/reflow.out" >&2; exit 1; }

python3 - "$TMP/frame.out" "$TMP/render.out" "$TMP/reflow.out" <<'PY'
import re, sys

frame_txt, render_txt, reflow_txt = (open(p).read() for p in sys.argv[1:4])

def need(pattern, text, what):
    m = re.search(pattern, text)
    if not m:
        print(f"BUDGETS FAIL: missing {what}")
        sys.exit(1)
    return m

# [1] daemon-side frame build 200x60 < 5 ms.
m = need(r"PERF_FRAME 200x60 cells=(\d+) build_us=([\d.]+) per_cell_ns=([\d.]+) json_us=([\d.]+) json_bytes=(\d+)",
         frame_txt, "PERF_FRAME line")
cells, build_us, per_cell_ns, json_us, json_bytes = (
    int(m.group(1)), float(m.group(2)), float(m.group(3)), float(m.group(4)), int(m.group(5)))
build_ms = build_us / 1000.0
frame_limit_ms = 5.0
print(f"frame_build_200x60_ms={build_ms:.3f} (limit {frame_limit_ms}) cells={cells} "
      f"per_cell_ns={per_cell_ns:.1f} json_ms={json_us/1000.0:.2f} json_bytes={json_bytes}")
if build_ms >= frame_limit_ms:
    print(f"BUDGETS FAIL: frame build {build_ms:.3f} ms >= {frame_limit_ms} ms")
    sys.exit(1)

# [2] client render: row damage < 1 ms, canvas 1200x800 < 5 ms, full frame sanity.
m = need(r"PERF render_full_ms=([\d.]+) render_full_max_ms=([\d.]+)", render_txt, "render_full")
full_ms, full_max_ms = float(m.group(1)), float(m.group(2))
m = need(r"PERF render_damage_ms=([\d.]+) render_damage_max_ms=([\d.]+)", render_txt, "render_damage")
dmg_ms, dmg_max_ms = float(m.group(1)), float(m.group(2))
m = need(r"PERF canvas_render_ms=([\d.]+) canvas_render_max_ms=([\d.]+)", render_txt, "canvas_render")
canvas_ms, canvas_max_ms = float(m.group(1)), float(m.group(2))
print(f"render_full_200x60_ms={full_ms:.3f} (max {full_max_ms:.3f}, sanity limit 30)")
print(f"render_damage_row_ms={dmg_ms:.3f} (max {dmg_max_ms:.3f}, limit 1.0)")
print(f"canvas_1200x800_ms={canvas_ms:.3f} (max {canvas_max_ms:.3f}, limit 5.0)")
fail = False
if dmg_ms >= 1.0:
    print(f"BUDGETS FAIL: row damage {dmg_ms:.3f} ms >= 1.0 ms"); fail = True
if canvas_ms >= 5.0:
    print(f"BUDGETS FAIL: canvas {canvas_ms:.3f} ms >= 5.0 ms"); fail = True
if full_ms >= 30.0:
    print(f"BUDGETS FAIL: full frame {full_ms:.3f} ms >= 30.0 ms"); fail = True

# [3] reflow on 500+ lines.
m = need(r"PERF_S6 reflow_narrow_200x60_to_120x80_ms=([\d.]+) "
         r"reflow_wide_120x80_to_200x60_ms=([\d.]+) lines=(\d+) cell_size=(\d+) "
         r"screen_bytes=(\d+) scrollback_bytes=(\d+) total_bytes=(\d+)", reflow_txt, "PERF_S6")
rn, rw, lines = float(m.group(1)), float(m.group(2)), int(m.group(3))
cell_size, screen_b, sb_b, total_b = (int(m.group(4)), int(m.group(5)),
                                     int(m.group(6)), int(m.group(7)))
print(f"reflow_narrow_ms={rn:.3f} reflow_wide_ms={rw:.3f} (limit 100) lines={lines}")
print(f"memory_estimate: cell_size={cell_size} screen_bytes={screen_b} "
      f"scrollback_bytes={sb_b} total_bytes={total_b} ({total_b/1048576:.2f} MiB)")
if rn >= 100.0 or rw >= 100.0:
    print(f"BUDGETS FAIL: reflow {rn:.3f}/{rw:.3f} ms >= 100 ms"); fail = True
if lines < 500:
    print(f"BUDGETS FAIL: only {lines} scrollback lines measured"); fail = True

if fail:
    sys.exit(1)
print("BUDGETS OK")
PY
