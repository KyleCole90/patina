#!/usr/bin/env bash
# Build the Rust server into the groups_collab target dir and (re)start slot 10's
# Rust test server in front of slot 10's Rails test server.
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-10}
SRC=${CANVAS_RUST_SRC:-$PWD}
(cd "$SRC/rust" && CARGO_TARGET_DIR=/scratch/cargo/groups_collab CC_x86_64_unknown_linux_musl=gcc LIBZ_SYS_STATIC=1 \
  mise exec rust@stable -- cargo build --quiet --release --target x86_64-unknown-linux-musl -p canvas-server)
mkdir -p tmp/groups-collab
# a running server holds the old file open, so replace it by rename
cp /scratch/cargo/groups_collab/x86_64-unknown-linux-musl/release/canvas-server tmp/groups-collab/canvas-server.new
mv tmp/groups-collab/canvas-server.new tmp/groups-collab/canvas-server
CANVAS_RUST_BIN=tmp/groups-collab/canvas-server CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-$SLOT \
  CANVAS_RUST_UPSTREAM=http://canvas-test-server-$SLOT:3000 \
  CANVAS_RUST_SERVER_ARGS="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT -e USE_OPTIMIZED_JS=true" \
  rust/scripts/rust-test-server.sh
