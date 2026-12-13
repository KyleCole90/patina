#!/usr/bin/env bash
# Gate 1 for users-w24: run.sh CASESET (slot SLOT, default 10).
set -euo pipefail
d="$(cd "$(dirname "$0")" && pwd)"
cd "$(git -C "$d" rev-parse --path-format=absolute --git-common-dir)/.."
SLOT=${SLOT:-10}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro"
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-/scratch/cargo/w24-users-accounts/x86_64-unknown-linux-musl/gate/canvas-server}
# The in-process BroadcastPolicy notification finder can outlive a
# database reset. Isolate cases with different notification catalogs.
case "$1" in
  notify|confirm|forms|pending|signup)
    rust/scripts/rails-test-server.sh --stop
    ;;
esac
rust/scripts/rails-test-server.sh >/dev/null
rust/scripts/rust-test-server.sh >/dev/null
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
reset="docker exec $CANVAS_TEST_SERVER_NAME curl -fs -m 30 -o /dev/null -H 'X-Canvas-Test-Reset: 1' http://localhost:3000/health_check"
seed="docker exec -i -e DISABLE_SPRING=1 -e CASESET=$1 $CANVAS_TEST_SERVER_NAME bundle exec rails runner - < '$d/seed.rb' && $reset"
python3 -B "$d/flows.py" "$1" "http://$(ip "$CANVAS_TEST_SERVER_NAME"):3000" "http://$(ip "$CANVAS_RUST_SERVER_NAME"):3000" "$seed" "canvas_test_$SLOT" "$CANVAS_TEST_SERVER_NAME"
