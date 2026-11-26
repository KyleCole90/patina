#!/usr/bin/env bash
# Build canvas-server (musl, release) and start slot 5's Rails and Rust test servers.
# Pass --worktree to build from /scratch/wt/submissions instead of the main checkout.
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-5}
target=x86_64-unknown-linux-musl
manifest=rust/Cargo.toml
if [[ "${1:-}" == "--worktree" ]]; then
  manifest=/scratch/wt/w9-sw/rust/Cargo.toml
fi

CARGO_TARGET_DIR=/scratch/cargo/w9-submissions-writes \
  CC_x86_64_unknown_linux_musl=gcc LIBZ_SYS_STATIC=1 \
  mise exec rust@stable -- cargo build --manifest-path "$manifest" --release --target "$target" -p canvas-server

mkdir -p rust/target/w9-sw-bin
cp "/scratch/cargo/w9-submissions-writes/$target/release/canvas-server" rust/target/w9-sw-bin/canvas-server.tmp
mv -f rust/target/w9-sw-bin/canvas-server.tmp rust/target/w9-sw-bin/canvas-server

slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_BIN="rust/target/w9-sw-bin/canvas-server"

rust/scripts/rails-test-server.sh
rust/scripts/rust-test-server.sh
