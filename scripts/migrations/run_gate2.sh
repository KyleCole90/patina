#!/usr/bin/env bash
# Runs Gate 2 (check suite, check-suite IDs only, rust and external modes)
# on SLOT=9 (at most 1 spec process at a time) for migrations primary spec files,
# and summarizes Gate 3 served-by-Rust counts from the Rust server log.
set -euo pipefail
cd "$(dirname "$0")/../../.."

SLOT=${SLOT:-9}
BIN=${CANVAS_RUST_BIN:-tmp/migrations/canvas-server}
OUT=${OUT:-tmp/migrations-gate2}
mkdir -p "$OUT"

# All 13 primary spec files for route group `migrations` (267 check-suite examples)
FILES=(
  spec/apis/v1/content_exports_api_controller_spec.rb
  spec/apis/v1/content_migrations_api_spec.rb
  spec/apis/v1/master_courses/master_templates_api_spec.rb
  spec/apis/v1/migrations_issues_api_spec.rb
  spec/selenium/content_migrations/content_exports_spec.rb
  spec/selenium/content_migrations/content_migrations_spec.rb
  spec/selenium/content_migrations/new_content_migrations_spec.rb
  spec/selenium/master_courses/add_remove_associations_spec.rb
  spec/selenium/master_courses/blueprint_associations_spec.rb
  spec/selenium/master_courses/blueprint_courses_sync_history_spec.rb
  spec/selenium/master_courses/blueprint_sidebar_spec.rb
  spec/selenium/offline_contents/offline_contents_spec.rb
)

slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_BIN="$BIN"

# Restart rust container fresh so Gate 3 logs contain only Gate 2 requests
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

for f in "${FILES[@]}"; do
  run_mode rust "$f"
done

# Also run ContentImportsController block in courses_api_spec.rb (30 examples)
run_block() {
  local mode=$1 target=$2 label=$3
  local env_args=(-e SUPPRESS_OUTPUT=1 -e USE_OPTIMIZED_JS=true "${slot_args[@]}")
  [[ $mode == external ]] && env_args+=(-e "$server" --env-from-file rust/config/test-mode.env)
  [[ $mode == rust ]] && env_args+=(-e "$rust_server" --env-from-file rust/config/test-mode.env)
  local log="$OUT/$mode-$label.log"
  local start
  start=$(date +%s)
  docker compose run --rm -T "${env_args[@]}" web bin/rspec "$target" >"$log" 2>&1 || true
  local counts
  counts=$(grep -E '^[0-9]+ examples?, ' "$log" | tail -1)
  echo "$mode $target $(( $(date +%s) - start ))s ${counts:-no summary, see $log}"
}

run_block rust "spec/apis/v1/courses_api_spec.rb:5788" "courses_api_course_copy"

# Capture Rust logs immediately after rust mode (Gate 3)
docker logs "$CANVAS_RUST_SERVER_NAME" > "$OUT/rust-server.log" 2>&1 || true

for f in "${FILES[@]}"; do
  run_mode external "$f"
done
run_block external "spec/apis/v1/courses_api_spec.rb:5788" "courses_api_course_copy"

MIG_PAT='path="(/api/v1/(courses|accounts|groups|users)/[^"]*/content_migrations|/api/v1/courses/[^"]*/course_copy|/api/v1/(courses|groups|users)/[^"]*/content_exports|/api/v1/courses/[^"]*/content_list|/courses/[^"]*/content_migrations|/courses/[^"]*/content_exports|/api/v1/courses/[^"]*/blueprint_templates|/api/v1/courses/[^"]*/blueprint_subscriptions|/api/v1/epub_exports|/api/v1/courses/[^"]*/epub_exports|/epub_exports)'
echo "=== GATE 3 MIGRATIONS LOG SUMMARY ==="
sed -r 's/\x1b\[[0-9;]*m//g' "$OUT/rust-server.log" | grep -E "$MIG_PAT" | grep -oE 'served="(rust|proxy)"' | sort | uniq -c || true
echo "=== GATE 3 FALLBACK REASONS ==="
sed -r 's/\x1b\[[0-9;]*m//g' "$OUT/rust-server.log" | grep -E "$MIG_PAT" | grep -oE 'fallback="[^"]*"' | sort | uniq -c | sort -rn || true
