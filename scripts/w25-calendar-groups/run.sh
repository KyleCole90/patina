#!/usr/bin/env bash
# Gate 1 for wave 25 calendar-groups: run.sh CASESET (seed.rb; notify-c diff.py)
set -euo pipefail
script_dir="$(cd "$(dirname "$0")" && pwd)"
export CASES_DIR="${CASES_DIR:-$script_dir}"
cd "$(git rev-parse --path-format=absolute --git-common-dir)/.."
SLOT=${SLOT:-15}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log ${EXTRA_RAILS_ARGS:-}"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true ${EXTRA_RUST_ARGS:-}"
rust/scripts/rails-test-server.sh >/dev/null
if [ -z "${RAILS_ONLY:-}" ]; then
  export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:?set CANVAS_RUST_BIN}
  [ -n "${SKIP_RUST_START:-}" ] || rust/scripts/rust-test-server.sh >/dev/null
fi
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
rust=$CANVAS_RUST_SERVER_NAME; [ -n "${RAILS_ONLY:-}" ] && rust=$CANVAS_TEST_SERVER_NAME
seed="docker exec -i -e DISABLE_SPRING=1 -e W25CG_SET=$1 $CANVAS_TEST_SERVER_NAME bundle exec rails runner - < $CASES_DIR/seed.rb"
python3 "$script_dir/../notify-c/diff.py" "$1" "http://$(ip "$CANVAS_TEST_SERVER_NAME"):3000" "http://$(ip "$rust"):3000" "$seed" "canvas_test_$SLOT" "$CANVAS_TEST_SERVER_NAME"
