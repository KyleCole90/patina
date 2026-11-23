#!/usr/bin/env bash
# Build the Rust server from /scratch/wt/files into /scratch/cargo/files and
# (re)start slot 8's Rust test server in front of slot 8's Rails test server.
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-8}
WT=${FILES_WT:-/scratch/wt/files}
if [[ -d "$WT/rust" ]]; then
  cp rust/crates/db/src/files_store.rs "$WT/rust/crates/db/src/files_store.rs"
  cp rust/crates/policy/src/files_facts.rs "$WT/rust/crates/policy/src/files_facts.rs"
  cp rust/crates/policy/src/folder.rs "$WT/rust/crates/policy/src/folder.rs"
  cp rust/crates/policy/src/attachment.rs "$WT/rust/crates/policy/src/attachment.rs"
  cp rust/crates/serializers/src/attachment.rs "$WT/rust/crates/serializers/src/attachment.rs"
  cp rust/crates/web/src/file_store.rs "$WT/rust/crates/web/src/file_store.rs"
  cp rust/crates/web/src/routes/files.rs "$WT/rust/crates/web/src/routes/files.rs"
  SRC="$WT/rust"
else
  SRC="$PWD/rust"
fi
(cd "$SRC" && CARGO_TARGET_DIR=/scratch/cargo/files CC_x86_64_unknown_linux_musl=gcc LIBZ_SYS_STATIC=1 \
  mise exec rust@stable -- cargo build --quiet --release --target x86_64-unknown-linux-musl -p canvas-server)
mkdir -p tmp/files-bin
cp /scratch/cargo/files/x86_64-unknown-linux-musl/release/canvas-server tmp/files-bin/canvas-server.new
mv tmp/files-bin/canvas-server.new tmp/files-bin/canvas-server
CANVAS_RUST_BIN=tmp/files-bin/canvas-server CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-$SLOT \
  CANVAS_RUST_UPSTREAM=http://canvas-test-server-$SLOT:3000 \
  CANVAS_RUST_SERVER_ARGS="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT -e USE_OPTIMIZED_JS=true" \
  rust/scripts/rust-test-server.sh
