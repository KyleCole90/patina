#!/usr/bin/env bash
# Gate 2 for yaml-compat: the given spec files' check-suite examples
# (rust/oracle/check-suite.txt) in `external` and `rust` modes on SLOT (default 3),
# 1 spec process at a time.
set -uo pipefail
d="$(cd "$(dirname "$0")" && pwd)"
cd "$(git -C "$d" rev-parse --path-format=absolute --git-common-dir)/.."

SLOT=${SLOT:-3}
OUT=${OUT:-tmp/gate2-yaml-compat}
mkdir -p "$OUT"

slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"

server=$(rust/scripts/rails-test-server.sh | tail -1) || exit 1
rust_server=$(rust/scripts/rust-test-server.sh | tail -1) || exit 1

chrome="canvas-selenium-$SLOT"
# shellcheck disable=SC2206
slot_args=($slot_env $mounts -e "SELENIUM_URL=http://$chrome:4444/wd/hub"
  -v "$PWD/rust/config/selenium.yml:/usr/src/app/config/selenium.yml:ro")

FILES=("$@")

MODES=${MODES:-"external rust"}

for f in "${FILES[@]}"; do
  mapfile -t examples < <(grep "^${f}\[" rust/oracle/check-suite.txt)
  base=$(echo "$f" | tr '/' '_')
  for mode in $MODES; do
    env_args=(-e SUPPRESS_OUTPUT=1 -e USE_OPTIMIZED_JS=true "${slot_args[@]}")
    [[ $mode == external ]] && env_args+=(-e "$server" --env-from-file rust/config/test-mode.env)
    [[ $mode == rust ]] && env_args+=(-e "$rust_server" --env-from-file rust/config/test-mode.env)
    log="$OUT/$mode-$base.log"
    start=$(date +%s)
    docker compose run --rm -T "${env_args[@]}" web bin/rspec "${examples[@]}" >"$log" 2>&1
    counts=$(grep -E '^[0-9]+ examples?, ' "$log" | tail -1)
    echo "$mode $f $(( $(date +%s) - start ))s ${counts:-no summary, see $log}"
  done
done
