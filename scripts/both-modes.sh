#!/usr/bin/env bash
# Run each spec file in-process (stock) and against the external Rails test
# server, one run at a time (both share canvas_test). Logs go to $OUT; one
# summary line per run: mode, file, wall seconds, rspec counts.
# Usage: rust/scripts/both-modes.sh [--only stock|external] spec/a_spec.rb ...
set -uo pipefail
cd "$(dirname "$0")/../.."
OUT=${OUT:-tmp/both-modes}
modes="stock external"
if [[ "${1:-}" == "--only" ]]; then modes=$2; shift 2; fi
mkdir -p "$OUT"
server=$(rust/scripts/rails-test-server.sh | tail -1) || exit 1
for f in "$@"; do
  for mode in $modes; do
    env_args=(-e SUPPRESS_OUTPUT=1)
    [[ $mode == external ]] && env_args+=(-e "$server")
    log="$OUT/$mode-$(basename "$f" .rb).log"
    start=$(date +%s)
    docker compose run --rm -T "${env_args[@]}" web bin/rspec "$f" >"$log" 2>&1
    counts=$(grep -E '^[0-9]+ examples?, ' "$log" | tail -1)
    echo "$mode $f $(( $(date +%s) - start ))s ${counts:-no summary, see $log}"
  done
done
