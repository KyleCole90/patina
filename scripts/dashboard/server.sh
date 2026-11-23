#!/usr/bin/env bash
# Build canvas-server into /scratch/cargo/dashboard and (re)start slot 11's
# Rust test server in front of slot 11's Rails test server.
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-11}
BUILD_ROOT=${BUILD_ROOT:-/scratch/wt/dashboard}

sync_if_changed() {
  cmp -s "$1" "$2" 2>/dev/null || cp "$1" "$2"
}

if [[ "$BUILD_ROOT" != "." && -d "$BUILD_ROOT/rust" ]]; then
  sync_if_changed rust/crates/db/src/dashboard_rows.rs "$BUILD_ROOT/rust/crates/db/src/dashboard_rows.rs"
  sync_if_changed rust/crates/web/src/routes/dashboard.rs "$BUILD_ROOT/rust/crates/web/src/routes/dashboard.rs"
  for f in rust/crates/web/src/routes/dashboard/*.rs; do
    sync_if_changed "$f" "$BUILD_ROOT/$f"
  done
  sync_if_changed rust/crates/web/src/page/mod.rs "$BUILD_ROOT/rust/crates/web/src/page/mod.rs"
  sync_if_changed rust/crates/web/src/page/layout.rs "$BUILD_ROOT/rust/crates/web/src/page/layout.rs"
  sync_if_changed rust/crates/web/src/page/shell.rs "$BUILD_ROOT/rust/crates/web/src/page/shell.rs"
fi

(cd "$BUILD_ROOT/rust" && CARGO_TARGET_DIR=/scratch/cargo/dashboard CC_x86_64_unknown_linux_musl=gcc LIBZ_SYS_STATIC=1 \
  mise exec rust@stable -- cargo build --quiet --release --target x86_64-unknown-linux-musl -p canvas-server)

mkdir -p tmp/dashboard
cp /scratch/cargo/dashboard/x86_64-unknown-linux-musl/release/canvas-server tmp/dashboard/canvas-server.new
mv tmp/dashboard/canvas-server.new tmp/dashboard/canvas-server

slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
CANVAS_TEST_SERVER_NAME=canvas-test-server-$SLOT \
  CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts" \
  rust/scripts/rails-test-server.sh >/dev/null

CANVAS_RUST_BIN=tmp/dashboard/canvas-server \
  CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-$SLOT \
  CANVAS_RUST_UPSTREAM=http://canvas-test-server-$SLOT:3000 \
  CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true" \
  rust/scripts/rust-test-server.sh
