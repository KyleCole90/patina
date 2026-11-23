#!/usr/bin/env bash
# Runs Gate 1 HTTP parity for route group `pacing` on SLOT (default 1).
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-1}
DB="canvas_test_${SLOT}"
SLOT_ENV="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=$DB"
MOUNTS="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"

export CANVAS_TEST_SERVER_NAME="canvas-test-server-${SLOT}"
export CANVAS_TEST_SERVER_ARGS="$SLOT_ENV -e USE_OPTIMIZED_JS=true $MOUNTS"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-${SLOT}"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-${SLOT}:3000"
export CANVAS_RUST_SERVER_ARGS="$SLOT_ENV -e USE_OPTIMIZED_JS=true"
export CANVAS_RUST_BIN="${CANVAS_RUST_BIN:-tmp/canvas-server-pacing}"

docker rm -f "$CANVAS_RUST_SERVER_NAME" >/dev/null 2>&1 || true
rails_env=$(rust/scripts/rails-test-server.sh | tail -1)
rust_env=$(rust/scripts/rust-test-server.sh | tail -1)
rails_url=${rails_env#CANVAS_EXTERNAL_SERVER=}
rust_url=${rust_env#CANVAS_EXTERNAL_SERVER=}

# Resolve container IPs so host python3 can reach them directly
rails_ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$CANVAS_TEST_SERVER_NAME")
rust_ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$CANVAS_RUST_SERVER_NAME")

SEED_CMD="docker exec -e DISABLE_SPRING=1 $CANVAS_TEST_SERVER_NAME bundle exec rails runner rust/scripts/pacing/seed.rb"
SETUP_JSON="/tmp/pacing_setup_${SLOT}.json"
eval "$SEED_CMD" | tail -n 1 > "$SETUP_JSON"

python3 rust/scripts/pacing/http_diff.py "http://${rails_ip}:3000" "http://${rust_ip}:3000" "$SETUP_JSON" "$SEED_CMD" "$DB"
