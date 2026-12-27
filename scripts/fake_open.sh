#!/usr/bin/env bash
# Fake opener for TADD_OPEN_CMD (S5 e2e): append every argument on its own line
# to $FAKE_OPEN_LOG (default /tmp/fake_open.log).
log="${FAKE_OPEN_LOG:-/tmp/fake_open.log}"
for arg in "$@"; do
  printf '%s\n' "$arg" >> "$log"
done
