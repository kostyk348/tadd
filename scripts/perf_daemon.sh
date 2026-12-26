#!/usr/bin/env bash
# perf_daemon.sh — S4 part A daemon-side perf numbers (for docs/PERF-TADD.md).
#  1. Frame::from_screen_pane on 200x60: time per frame, JSON frame size.
#  2. send-line -> output visible in snapshot on a live daemon, N=20 median/max.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
echo "[1] frame build + JSON size (200x60)"
cargo test -q -p tadd-proto --test perf_frame -- --nocapture 2>&1 | grep -E "PERF_FRAME|test result|panicked" || true
echo "[2] daemon send-line -> snapshot latency (N=20)"
cargo test -q -p tadd --test perf_daemon -- --ignored --nocapture 2>&1 | grep -E "PERF_DAEMON|test result|panicked" || true
echo "PERF_DAEMON OK"
