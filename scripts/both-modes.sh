#!/usr/bin/env bash
# Run each spec file in-process (stock), against the external Rails test
# server (external), and against the Rust server proxying to it (rust), one
# run at a time (all share canvas_test). Logs go to $OUT; one summary line
# per run: mode, file, wall seconds, rspec counts.
# Usage: rust/scripts/both-modes.sh [--only "stock external rust"] spec/a_spec.rb ...
set -uo pipefail
cd "$(dirname "$0")/../.."
OUT=${OUT:-tmp/both-modes}
modes="stock external"
if [[ "${1:-}" == "--only" ]]; then modes=$2; shift 2; fi
mkdir -p "$OUT"
# selenium needs the production build; the dev build's React warnings fail examples
export CANVAS_TEST_SERVER_ARGS=${CANVAS_TEST_SERVER_ARGS:--e USE_OPTIMIZED_JS=true}
server=$(rust/scripts/rails-test-server.sh | tail -1) || exit 1
if [[ " $modes " == *" rust "* ]]; then
  rust_server=$(rust/scripts/rust-test-server.sh | tail -1) || exit 1
fi
for f in "$@"; do
  for mode in $modes; do
    env_args=(-e SUPPRESS_OUTPUT=1 -e USE_OPTIMIZED_JS=true)
    [[ $mode == external ]] && env_args+=(-e "$server" --env-from-file rust/config/test-mode.env)
    [[ $mode == rust ]] && env_args+=(-e "$rust_server" --env-from-file rust/config/test-mode.env)
    log="$OUT/$mode-$(basename "${f%%[*}" .rb).log"
    start=$(date +%s)
    docker compose run --rm -T "${env_args[@]}" web bin/rspec "$f" >"$log" 2>&1
    counts=$(grep -E '^[0-9]+ examples?, ' "$log" | tail -1)
    echo "$mode $f $(( $(date +%s) - start ))s ${counts:-no summary, see $log}"
  done
done
