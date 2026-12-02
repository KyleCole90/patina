#!/usr/bin/env bash
# Gate 1 for grading-content-tail: GROUP=<cases_*.py suffix> SLOT=<n>
# CANVAS_RUST_BIN=<relative binary path>. Run from the shared checkout.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
cd "$(dirname "$(git -C "$here" rev-parse --path-format=absolute --git-common-dir)")"
SLOT=${SLOT:-7}
GROUP=${GROUP:?GROUP}
DB="canvas_test_${SLOT}"
SLOT_ENV="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=$DB"
MOUNTS="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-${SLOT}"
export CANVAS_TEST_SERVER_ARGS="$SLOT_ENV -e USE_OPTIMIZED_JS=true $MOUNTS"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-${SLOT}"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-${SLOT}:3000"
export CANVAS_RUST_SERVER_ARGS="$SLOT_ENV -e USE_OPTIMIZED_JS=true -e RUST_MIN_STACK=16777216"
: "${CANVAS_RUST_BIN:?CANVAS_RUST_BIN}"
rust/scripts/rails-test-server.sh | tail -1 >/dev/null
rust/scripts/rust-test-server.sh | tail -1 >/dev/null
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
docker cp "$here/${SEED:-seed.rb}" "$CANVAS_TEST_SERVER_NAME:/tmp/rgc_seed.rb"
SEED_CMD="docker exec -e DISABLE_SPRING=1 $CANVAS_TEST_SERVER_NAME bundle exec rails runner /tmp/rgc_seed.rb 2>/dev/null"
PYTHONPATH="$here" python3 "$here/http_diff.py" "http://$(ip "$CANVAS_TEST_SERVER_NAME"):3000" \
  "http://$(ip "$CANVAS_RUST_SERVER_NAME"):3000" "$SEED_CMD" "$DB" "$GROUP"
