#!/usr/bin/env bash
# Runs Gate 2 (check suite, check-suite IDs only, rust and external modes)
# on SLOT=4 (at most 1 spec process at a time) for all 7 polls-ai spec files,
# and summarizes Gate 3 served-by-Rust counts from the Rust server log.
set -euo pipefail
cd "$(dirname "$0")/../../.."

SLOT=${SLOT:-4}
BIN=${CANVAS_RUST_BIN:-tmp/polls-ai/canvas-server}
OUT=${OUT:-tmp/polls-ai/gate2}
MODE=${1:-both}
mkdir -p "$OUT"

FILES=(
  spec/apis/v1/polling/polls_api_spec.rb
  spec/apis/v1/polling/poll_choices_api_spec.rb
  spec/apis/v1/polling/poll_sessions_api_spec.rb
  spec/apis/v1/polling/poll_submissions_api_spec.rb
  spec/apis/v1/smart_search_api_spec.rb
  spec/selenium/ai_experiences/ai_experiences_index_spec.rb
  spec/selenium/ai_experiences/ai_experiences_create_edit_page_spec.rb
)

slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
export CANVAS_RUST_BIN="$BIN"

server=$(rust/scripts/rails-test-server.sh | tail -1)
rust_server=""
if [[ "$MODE" == "both" || "$MODE" == "rust" ]]; then
  # Restart rust container fresh so Gate 3 logs contain only Gate 2 requests
  docker rm -f "$CANVAS_RUST_SERVER_NAME" >/dev/null 2>&1 || true
  rust_server=$(rust/scripts/rust-test-server.sh | tail -1)
fi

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
  grep "^${file}\[" rust/oracle/check-suite.txt > "$ids_file"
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

if [[ "$MODE" == "both" || "$MODE" == "rust" ]]; then
  for f in "${FILES[@]}"; do
    run_mode rust "$f"
  done
  # Capture Rust logs immediately after rust mode (Gate 3)
  docker logs "$CANVAS_RUST_SERVER_NAME" > "$OUT/rust-server.log" 2>&1 || true
fi

if [[ "$MODE" == "both" || "$MODE" == "external" ]]; then
  for f in "${FILES[@]}"; do
    run_mode external "$f"
  done
fi

if [[ "$MODE" == "both" || "$MODE" == "rust" ]]; then
  POLLS_AI_RE='(/api/v1/polls|/api/v1/poll_sessions/|/api/v1/courses/[0-9]+/smartsearch|/api/v1/courses/[0-9]+/ai_experiences|/courses/[0-9]+/ai_experiences)'
  echo "=== GATE 3 POLLS-AI LOG SUMMARY ==="
  sed -r 's/\x1b\[[0-9;]*m//g' "$OUT/rust-server.log" | grep -E "$POLLS_AI_RE" | grep -oE 'served="(rust|proxy)"' | sort | uniq -c || true
  echo "=== GATE 3 FALLBACK REASONS ==="
  sed -r 's/\x1b\[[0-9;]*m//g' "$OUT/rust-server.log" | grep -E "$POLLS_AI_RE" | grep -oE 'fallback="[^"]*"' | sort | uniq -c | sort -rn || true
  echo "=== GATE 3 PROXY LINES ==="
  sed -r 's/\x1b\[[0-9;]*m//g' "$OUT/rust-server.log" | grep -E "$POLLS_AI_RE" | grep 'served="proxy"' || true
fi
