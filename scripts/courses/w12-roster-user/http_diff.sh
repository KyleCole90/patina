#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../../../.."
slot=${SLOT:-9}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
slot_env="-e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME=canvas-test-server-$slot
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-$slot
export CANVAS_RUST_UPSTREAM=http://canvas-test-server-$slot:3000
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
rust/scripts/rails-test-server.sh >/dev/null
CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-} rust/scripts/rust-test-server.sh >/dev/null
mkdir -p tmp/w12-courses
setup=tmp/w12-courses/roster-user-setup.json
run="docker exec -e AVATARS=${AVATARS:-0} -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot $web bin/rails runner"
$run rust/scripts/courses/w12-roster-user/setup.rb 2>&1 | grep '^{' >"$setup"
python3 rust/scripts/courses/w12-roster-user/http_diff.py \
  "http://$(ip canvas-test-server-$slot):3000" "http://$(ip canvas-rust-test-server-$slot):3000" \
  "$setup" "$run rust/scripts/courses/w12-roster-user/verify.rb"
