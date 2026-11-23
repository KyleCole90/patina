#!/usr/bin/env bash
# Build the Rust server into the inbox target dir and (re)start slot 5's
# Rust test server in front of slot 5's Rails test server.
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-5}
SRC=${CANVAS_RUST_SRC:-$PWD}
(cd "$SRC/rust" && CARGO_TARGET_DIR=/scratch/cargo/inbox CC_x86_64_unknown_linux_musl=gcc LIBZ_SYS_STATIC=1 \
  mise exec rust@stable -- cargo build --quiet --release --target x86_64-unknown-linux-musl -p canvas-server)
mkdir -p tmp/inbox
cp /scratch/cargo/inbox/x86_64-unknown-linux-musl/release/canvas-server tmp/inbox/canvas-server.new
mv tmp/inbox/canvas-server.new tmp/inbox/canvas-server
CANVAS_RUST_BIN=tmp/inbox/canvas-server CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-$SLOT \
  CANVAS_RUST_UPSTREAM=http://canvas-test-server-$SLOT:3000 \
  CANVAS_RUST_SERVER_ARGS="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT -e USE_OPTIMIZED_JS=true" \
  rust/scripts/rust-test-server.sh
