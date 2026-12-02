#!/usr/bin/env bash
# Start slot $SLOT's Rails and Rust test servers (both-modes.sh's slot
# layout). Usage: servers.sh [RUST_BIN relative to the repo]  |  servers.sh --stop
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-3}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME=canvas-test-server-$SLOT
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-$SLOT
export CANVAS_RUST_UPSTREAM=http://canvas-test-server-$SLOT:3000
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
if [[ ${1:-} == --stop ]]; then rust/scripts/rust-test-server.sh --stop; rust/scripts/rails-test-server.sh --stop; exit; fi
rust/scripts/rails-test-server.sh | tail -1
[[ -n ${1:-} ]] && CANVAS_RUST_BIN=$1 rust/scripts/rust-test-server.sh | tail -1
