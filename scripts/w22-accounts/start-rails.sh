#!/usr/bin/env bash
# Start slot SLOT's Rails test server (no Rust), from the main checkout.
set -euo pipefail
SLOT=${SLOT:-17}
cd /home/kyle/dev/canvas-lms
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
rust/scripts/rails-test-server.sh
