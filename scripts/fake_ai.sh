#!/usr/bin/env bash
# Deterministic AI provider for S3 tests: reads the prompt on stdin, prints an
# answer on stdout. Prompt containing FIX (case-insensitive) -> a corrected
# command; otherwise an "explanation" of the Command: line from the prompt.
set -u

prompt=$(cat)

if printf '%s' "$prompt" | grep -qi 'FIX'; then
  printf 'echo AIFIX-42\n'
  exit 0
fi

cmd=$(printf '%s\n' "$prompt" | sed -n 's/^Command:[[:space:]]*//p' | head -n 1)
printf 'AI-EXPLAINED: %s\n' "$cmd"
