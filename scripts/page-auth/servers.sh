#!/usr/bin/env bash
# Start slot 16's Rails and Rust test servers with the page-auth binary.
# Run from the shared checkout; pass the built binary as $1.
set -euo pipefail
cd /home/kyle/dev/canvas-lms
slot=${SLOT:-16}
bin=${1:?binary}
mkdir -p rust/target/w12-page-auth
rm -f rust/target/w12-page-auth/canvas-server; cp "$bin" rust/target/w12-page-auth/canvas-server
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
slot_env="-e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot"
CANVAS_TEST_SERVER_NAME=canvas-test-server-$slot \
  CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts" \
  rust/scripts/rails-test-server.sh >/dev/null
CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-$slot CANVAS_RUST_UPSTREAM=http://canvas-test-server-$slot:3000 \
  CANVAS_RUST_BIN=rust/target/w12-page-auth/canvas-server \
  CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true" \
  rust/scripts/rust-test-server.sh
