#!/usr/bin/env bash
set -euo pipefail
script_dir="$(cd "$(dirname "$0")" && pwd)"
cd /home/kyle/dev/canvas-lms
SLOT=${SLOT:-2}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
: "${CANVAS_RUST_BIN:?set CANVAS_RUST_BIN}"
rust/scripts/rails-test-server.sh >/dev/null
rust/scripts/rust-test-server.sh >/dev/null
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
seed="(sed '/^puts out.to_json/d' $script_dir/../w25-assignments/seed.rb; cat $script_dir/seed.rb) | docker exec -i -e DISABLE_SPRING=1 $CANVAS_TEST_SERVER_NAME bundle exec rails runner - 2>'${SEED_LOG:-/dev/null}'"
CASES_DIR="$script_dir" python3 "$PWD/rust/scripts/timeparse/diff.py" "$1" "http://$(ip "$CANVAS_TEST_SERVER_NAME"):3000" "http://$(ip "$CANVAS_RUST_SERVER_NAME"):3000" "$seed" "canvas_test_$SLOT" "$CANVAS_TEST_SERVER_NAME"
