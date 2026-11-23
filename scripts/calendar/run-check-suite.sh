#!/usr/bin/env bash
# Runs check-suite examples for the given spec files on SLOT=7 in both
# external (Rails-only) and rust modes (1 spec process at a time), and
# prints summary counts.
# Usage: CANVAS_RUST_BIN=tmp/calendar-server-bin rust/scripts/calendar/run-check-suite.sh [--only "external rust"] spec/a_spec.rb ...
set -uo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-7}
OUT=${OUT:-tmp/calendar-suite}
modes="external rust"
if [[ "${1:-}" == "--only" ]]; then modes=$2; shift 2; fi
mkdir -p "$OUT"

slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"

chrome="canvas-selenium-$SLOT"
if ! docker ps --format '{{.Names}}' | grep -qx "$chrome"; then
  network=$(docker inspect canvas-lms-postgres-1 -f '{{range $k, $v := .NetworkSettings.Networks}}{{$k}}{{end}}')
  docker run -d --rm --init --name "$chrome" --network "$network" --shm-size 2g \
    selenium/standalone-chromium:145.0 >/dev/null || exit 1
fi
slot_args=($slot_env $mounts -e "SELENIUM_URL=http://$chrome:4444/wd/hub"
  -v "$PWD/rust/config/selenium.yml:/usr/src/app/config/selenium.yml:ro")

rails_env=$(rust/scripts/rails-test-server.sh | tail -1) || exit 1
if [[ " $modes " == *" rust "* ]]; then
  rust_env=$(rust/scripts/rust-test-server.sh | tail -1) || exit 1
fi

for f in "$@"; do
  mapfile -t ids < <(grep -F "${f}[" rust/oracle/check-suite.txt || true)
  if [[ ${#ids[@]} -eq 0 ]]; then
    echo "SKIP $f (no check-suite examples)"
    continue
  fi
  for mode in $modes; do
    env_args=(-e SUPPRESS_OUTPUT=1 -e USE_OPTIMIZED_JS=true "${slot_args[@]}")
    [[ $mode == external ]] && env_args+=(-e "$rails_env" --env-from-file rust/config/test-mode.env)
    [[ $mode == rust ]] && env_args+=(-e "$rust_env" --env-from-file rust/config/test-mode.env)
    log="$OUT/$mode-$(basename "$f" .rb).log"
    start=$(date +%s)
    docker compose run --rm -T "${env_args[@]}" web bin/rspec "${ids[@]}" >"$log" 2>&1
    counts=$(grep -E '^[0-9]+ examples?, ' "$log" | tail -1)
    echo "$mode $f (${#ids[@]} suite) $(( $(date +%s) - start ))s ${counts:-no summary, see $log}"
  done
done
