#!/usr/bin/env bash
# Gate 1 (HTTP parity + Ruby worker execution differential) for migrations on slot SLOT (default 9).
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:-9}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
mkdir -p tmp/migrations
setup=tmp/migrations/setup.json
slot_env="-e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$slot"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$slot"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$slot:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"

if [[ -z "${CANVAS_RUST_BIN:-}" ]]; then
  (cd rust && CARGO_TARGET_DIR=/scratch/cargo/migrations CC_x86_64_unknown_linux_musl=gcc LIBZ_SYS_STATIC=1 \
    mise exec rust@stable -- cargo build --quiet --release --target x86_64-unknown-linux-musl -p canvas-server)
  docker rm -f "$CANVAS_RUST_SERVER_NAME" >/dev/null 2>&1 || true
  rm -f tmp/migrations/canvas-server
  cp /scratch/cargo/migrations/x86_64-unknown-linux-musl/release/canvas-server tmp/migrations/canvas-server
  export CANVAS_RUST_BIN=tmp/migrations/canvas-server
fi

# Restart rust server fresh so Gate 1 served log is clean
docker rm -f "$CANVAS_RUST_SERVER_NAME" >/dev/null 2>&1 || true
rust/scripts/rails-test-server.sh >/dev/null
rust/scripts/rust-test-server.sh >/dev/null

setup_log=tmp/migrations/setup.log
docker compose run --rm -T --env-from-file rust/config/test-mode.env -e RAILS_ENV=test -e DISABLE_SPRING=1 $slot_env $mounts web \
  bin/rails runner rust/scripts/migrations/http_setup.rb >"$setup_log" 2>&1 || { tail -n 40 "$setup_log" >&2; exit 1; }
grep '^{' "$setup_log" >"$setup"

SLOT=$slot bash rust/scripts/migrations/db.sh snap

# Worker drain command runs pending Delayed::Jobs via Ruby inside canvas-test-server-$slot
worker_cmd="docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot canvas-test-server-$slot bin/rails runner rust/scripts/migrations/drain_worker.rb | grep '^{'"

python3 rust/scripts/migrations/http_diff.py \
  "http://$(ip canvas-test-server-$slot):3000" \
  "http://$(ip canvas-rust-test-server-$slot):3000" \
  "$setup" \
  "SLOT=$slot bash rust/scripts/migrations/db.sh restore" \
  "SLOT=$slot bash rust/scripts/migrations/db.sh state" \
  "$worker_cmd"
