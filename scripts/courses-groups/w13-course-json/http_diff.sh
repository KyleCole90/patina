#!/usr/bin/env bash
# Gate 1 for course_json nicknames and term overrides. Usage: SLOT=n CANVAS_RUST_BIN=... http_diff.sh
set -euo pipefail
cd "$(dirname "$0")/../../../.."
slot=${SLOT:?}
slot_env="-e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot"
export CANVAS_TEST_SERVER_NAME=canvas-test-server-$slot
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-$slot
export CANVAS_RUST_UPSTREAM=http://canvas-test-server-$slot:3000
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
rust/scripts/rails-test-server.sh >/dev/null
rust/scripts/rust-test-server.sh >/dev/null
python3 rust/scripts/courses-groups/w13-course-json/http_diff.py "$slot"
