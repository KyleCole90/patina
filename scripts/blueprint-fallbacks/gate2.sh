#!/usr/bin/env bash
# Gate 2 for blueprint-fallbacks: check-suite ids of the given spec files,
# rust then external mode, on SLOT=4. ROUTE_RE filters the gate 3 log.
# Usage: SLOT=4 CANVAS_RUST_BIN=tmp/canvas-server-slot4 ROUTE_RE=regex gate2.sh spec/a_spec.rb ...
set -euo pipefail
cd "$(dirname "$(git -C "$(dirname "$0")" rev-parse --path-format=absolute --git-common-dir)")"

SLOT=${SLOT:-4}
BIN=${CANVAS_RUST_BIN:-tmp/canvas-server-slot4}
OUT=${OUT:-tmp/bp-gate2}
mkdir -p "$OUT"

FILES=("$@")

slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -e RUST_MIN_STACK=16777216"
export CANVAS_RUST_BIN="$BIN"

docker rm -f "$CANVAS_RUST_SERVER_NAME" >/dev/null 2>&1 || true
server=$(rust/scripts/rails-test-server.sh | tail -1)
rust_server=$(rust/scripts/rust-test-server.sh | tail -1)

chrome="canvas-selenium-$SLOT"
if ! docker ps --format '{{.Names}}' | grep -qx "$chrome"; then
  network=$(docker inspect canvas-lms-postgres-1 -f '{{range $k, $v := .NetworkSettings.Networks}}{{$k}}{{end}}')
  docker run -d --rm --init --name "$chrome" --network "$network" --shm-size 2g \
    selenium/standalone-chromium:145.0 >/dev/null
fi
# shellcheck disable=SC2206
slot_args=($slot_env $mounts -e "SELENIUM_URL=http://$chrome:4444/wd/hub"
  -v "$PWD/rust/config/selenium.yml:/usr/src/app/config/selenium.yml:ro")

run_mode() {
  local mode=$1 file=$2
  local base
  base=$(basename "$file" .rb)
  local ids_file="$OUT/ids-$base.txt"
  grep "^${file}\[" rust/oracle/check-suite.txt > "$ids_file" || true
  if [[ ! -s "$ids_file" ]]; then
    echo "$file" > "$ids_file"
  fi
  local env_args=(-e SUPPRESS_OUTPUT=1 -e USE_OPTIMIZED_JS=true "${slot_args[@]}")
  [[ $mode == external ]] && env_args+=(-e "$server" --env-from-file rust/config/test-mode.env)
  [[ $mode == rust ]] && env_args+=(-e "$rust_server" --env-from-file rust/config/test-mode.env)
  local log="$OUT/$mode-$base.log"
  local start
  start=$(date +%s)
  # shellcheck disable=SC2046
  docker compose run --rm -T "${env_args[@]}" web bin/rspec $(cat "$ids_file") >"$log" 2>&1 || true
  local counts
  counts=$(grep -E '^[0-9]+ examples?, ' "$log" | tail -1)
  echo "$mode $file $(( $(date +%s) - start ))s ${counts:-no summary, see $log}"
}

MODE=${MODE:-both}
if [[ "$MODE" == both || "$MODE" == rust ]]; then
  for f in "${FILES[@]}"; do
    run_mode rust "$f"
  done
  docker logs "$CANVAS_RUST_SERVER_NAME" > "$OUT/rust-server.log" 2>&1 || true
fi

if [[ "$MODE" == both || "$MODE" == external ]]; then
  for f in "${FILES[@]}"; do
    run_mode external "$f"
  done
fi

if [[ "$MODE" == both || "$MODE" == rust ]]; then
  echo "=== GATE 3 ==="
  sed -r 's/\x1b\[[0-9;]*m//g' "$OUT/rust-server.log" | grep -E "path=\"[^\"]*(${ROUTE_RE:-.*})" | grep -oE 'served="(rust|proxy)"|fallback="[^"]*"' | sort | uniq -c || true
fi
