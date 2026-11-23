#!/usr/bin/env bash
# Build the Rust server into its own target dir and (re)start a slot's Rust
# test server with that binary, for page-parity and the page specs.
# Usage: rust/scripts/page-parity/server.sh   SLOT=1 (default); CANVAS_RUST_SRC
# builds another checkout's rust dir (a clean worktree)
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-1}
(cd "${CANVAS_RUST_SRC:-rust}" && CARGO_TARGET_DIR=/scratch/cargo/nav CC_x86_64_unknown_linux_musl=gcc LIBZ_SYS_STATIC=1 \
  mise exec rust@stable -- cargo build --quiet --release --target x86_64-unknown-linux-musl -p canvas-server)
mkdir -p tmp/page-parity
# a running server holds the old file open, so replace it by rename
cp /scratch/cargo/nav/x86_64-unknown-linux-musl/release/canvas-server tmp/page-parity/canvas-server.new
mv tmp/page-parity/canvas-server.new tmp/page-parity/canvas-server
CANVAS_RUST_BIN=tmp/page-parity/canvas-server CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-$SLOT \
  CANVAS_RUST_UPSTREAM=http://canvas-test-server-$SLOT:3000 \
  CANVAS_RUST_SERVER_ARGS="-e CANVAS_DATABASE_TEST=canvas_test_$SLOT -e USE_OPTIMIZED_JS=true" \
  rust/scripts/rust-test-server.sh
