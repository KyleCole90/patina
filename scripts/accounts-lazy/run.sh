#!/usr/bin/env bash
# Gate 1 for accounts-lazy: run.sh [CASE_FILTER]   (SLOT, CANVAS_RUST_BIN)
set -euo pipefail
d="$(cd "$(dirname "$0")" && pwd)"
cd "$(git -C "$d" rev-parse --path-format=absolute --git-common-dir)/.."
SLOT=${SLOT:-6}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts -v /usr/src/app/log"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-rust/target/w17-accounts-lazy/canvas-server}
rust/scripts/rails-test-server.sh >/dev/null
rust/scripts/rust-test-server.sh >/dev/null
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
rails="http://$(ip "$CANVAS_TEST_SERVER_NAME"):3000"; rust="http://$(ip "$CANVAS_RUST_SERVER_NAME"):3000"
seed=$(docker exec -i -e DISABLE_SPRING=1 "$CANVAS_TEST_SERVER_NAME" bundle exec rails runner - < "$d/seed.rb" | grep '^{')
python3 -B "$d/diff.py" "$rails" "$rust" "$seed" "canvas_test_$SLOT" "${1:-}"
