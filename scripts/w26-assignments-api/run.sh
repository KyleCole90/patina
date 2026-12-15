#!/usr/bin/env bash
set -euo pipefail
script_dir="$(cd "$(dirname "$0")" && pwd)"
cd "$(git rev-parse --path-format=absolute --git-common-dir)/.."
export PYTHONDONTWRITEBYTECODE=1 PYTHONUNBUFFERED=1
SLOT=${SLOT:-1}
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
python3 -c 'import sys; sys.path.insert(0,"rust/scripts"); import gate_db; gate_db.restore(sys.argv[1], "", sys.argv[2])' "canvas_test_$SLOT" "$((SLOT + 1))"
seed="docker exec -i -e DISABLE_SPRING=1 $CANVAS_TEST_SERVER_NAME bundle exec rails runner - < $script_dir/seed.rb 2>${SEED_LOG:-/dev/stderr}"
CASES_DIR="$script_dir" python3 "$PWD/rust/scripts/timeparse/diff.py" "$1" "http://$(ip "$CANVAS_TEST_SERVER_NAME"):3000" "http://$(ip "$CANVAS_RUST_SERVER_NAME"):3000" "$seed" "canvas_test_$SLOT" "$CANVAS_TEST_SERVER_NAME"
