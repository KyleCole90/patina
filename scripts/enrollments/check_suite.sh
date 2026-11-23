#!/usr/bin/env bash
# Gate 2 & 3 runner for route group `enrollments` on slot 13:
# Runs ONLY the check-suite example IDs from rust/oracle/check-suite.txt for each
# given spec file, in both `external` (Rails-only) and `rust` modes in one session,
# using one `bin/rspec` invocation per file+mode (at most 1 spec process at a time).
set -uo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-13}
OUT=${OUT:-tmp/enrollments-gate2}
MODES=${MODES:-"external rust"}
BIN=${CANVAS_RUST_BIN:-tmp/canvas-server-enrollments}
mkdir -p "$OUT"

slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME=canvas-test-server-$SLOT
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-$SLOT
export CANVAS_RUST_UPSTREAM=http://canvas-test-server-$SLOT:3000
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
export CANVAS_RUST_BIN="$BIN"

chrome=canvas-selenium-$SLOT
if ! docker ps --format '{{.Names}}' | grep -qx "$chrome"; then
  network=$(docker inspect canvas-lms-postgres-1 -f '{{range $k, $v := .NetworkSettings.Networks}}{{$k}}{{end}}')
  docker run -d --rm --init --name "$chrome" --network "$network" --shm-size 2g \
    selenium/standalone-chromium:145.0 >/dev/null || exit 1
fi
# shellcheck disable=SC2206
slot_args=($slot_env $mounts -e "SELENIUM_URL=http://$chrome:4444/wd/hub"
  -v "$PWD/rust/config/selenium.yml:/usr/src/app/config/selenium.yml:ro")

server=$(rust/scripts/rails-test-server.sh | tail -1) || exit 1
if [[ " $MODES " == *" rust "* ]]; then
  rust_server=$(rust/scripts/rust-test-server.sh | tail -1) || exit 1
fi

for f in "$@"; do
  mapfile -t ids < <(grep "^${f}\[" rust/oracle/check-suite.txt)
  if [[ ${#ids[@]} -eq 0 ]]; then
    echo "SKIP $f (no check-suite IDs)"
    continue
  fi
  base=$(basename "$f" .rb)
  for mode in $MODES; do
    env_args=(-e SUPPRESS_OUTPUT=1 -e USE_OPTIMIZED_JS=true "${slot_args[@]}")
    [[ $mode == external ]] && env_args+=(-e "$server" --env-from-file rust/config/test-mode.env)
    [[ $mode == rust ]] && env_args+=(-e "$rust_server" --env-from-file rust/config/test-mode.env)
    log="$OUT/$mode-$base.log"
    start=$(date +%s)
    docker compose run --rm -T "${env_args[@]}" web bin/rspec "${ids[@]}" >"$log" 2>&1
    rc=$?
    counts=$(grep -E '^[0-9]+ examples?, ' "$log" | tail -1)
    echo "$mode $f (${#ids[@]} ids) $(( $(date +%s) - start ))s rc=$rc ${counts:-no summary, see $log}"
  done
done
