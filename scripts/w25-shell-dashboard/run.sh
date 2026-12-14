#!/usr/bin/env bash
# Gate 1 for wave 25 shell-dashboard: run.sh SET (see cases.py SETS).
# SET=shard seeds a default Switchman shard and a second one, as
# Switchman::TestHelper does; SET=noshard removes them first.
set -euo pipefail
script_dir="$(cd "$(dirname "$0")" && pwd)"
export CASES_DIR="$script_dir"
cd /home/kyle/dev/canvas-lms
SLOT=${SLOT:-12}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:?set CANVAS_RUST_BIN}
export RUST_C=$CANVAS_RUST_SERVER_NAME
rust/scripts/rails-test-server.sh >/dev/null
rust/scripts/rust-test-server.sh >/dev/null
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
seed="docker exec -i -e DISABLE_SPRING=1 -e W25_SET=$1 $CANVAS_TEST_SERVER_NAME bundle exec rails runner - < $script_dir/seed.rb"
python3 "$script_dir/diff.py" "$1" "http://$(ip "$CANVAS_TEST_SERVER_NAME"):3000" "http://$(ip "$CANVAS_RUST_SERVER_NAME"):3000" "$seed" "canvas_test_$SLOT" "$CANVAS_TEST_SERVER_NAME"
