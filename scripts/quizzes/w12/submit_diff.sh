#!/usr/bin/env bash
# Gate 1 for the web quiz submit port. SLOT and CANVAS_RUST_BIN as for both-modes.sh.
set -euo pipefail
cd "$(dirname "$0")/../../../.."
SLOT=${SLOT:-12}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
rails_url=$(rust/scripts/rails-test-server.sh | tail -1 | cut -d= -f2)
rust_url=$(rust/scripts/rust-test-server.sh | tail -1 | cut -d= -f2)
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}} {{end}}' "$1" | awk '{print $1}'; }
rails_url=${rails_url/canvas-test-server-$SLOT/$(ip canvas-test-server-$SLOT)}
rust_url=${rust_url/canvas-rust-test-server-$SLOT/$(ip canvas-rust-test-server-$SLOT)}
echo "rails=$rails_url rust=$rust_url"
SLOT=$SLOT python3 rust/scripts/quizzes/w12/submit_diff.py "$rails_url" "$rust_url"
