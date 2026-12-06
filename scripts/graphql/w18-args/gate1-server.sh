#!/usr/bin/env bash
# Start slot $SLOT's Rust server on $CANVAS_RUST_BIN, then run gate1.sh (for gate4.sh).
set -uo pipefail
SLOT=${SLOT:-4}
cd "$(git -C "$(dirname "$0")" rev-parse --show-toplevel)"
# the server's docker compose project is the shared checkout's
main=$(git rev-parse --path-format=absolute --git-common-dir)/..
bin=$(realpath "$CANVAS_RUST_BIN")
(cd "$main" && CANVAS_RUST_BIN=$bin CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-$SLOT CANVAS_RUST_UPSTREAM=http://canvas-test-server-$SLOT:3000 \
  CANVAS_RUST_SERVER_ARGS="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT -e USE_OPTIMIZED_JS=true" \
  "$main/rust/scripts/rust-test-server.sh" >/dev/null)
SKIP_SETUP=1 "$(dirname "$0")/gate1.sh" "$@"
