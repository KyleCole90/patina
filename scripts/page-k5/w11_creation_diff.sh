#!/usr/bin/env bash
# Gate 1 (HTTP parity) for wave 11 page-k5: K-5 course creation settings & user_profile API.
set -euo pipefail
REPO=${CANVAS_MAIN_REPO:-/home/kyle/dev/canvas-lms}
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
cd "$REPO"
SLOT=${SLOT:-1}
DB="canvas_test_$SLOT"
WEB=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }

mkdir -p tmp/w11-page-k5
SETUP=tmp/w11-page-k5/setup-w11-creation-$SLOT.json

ENV_ARGS=()
while IFS= read -r line; do
  [[ -z "$line" || "$line" == \#* ]] && continue
  ENV_ARGS+=(-e "$line")
done < rust/config/test-mode.env

docker exec canvas-lms-redis-1 redis-cli -n $((SLOT + 1)) FLUSHDB >/dev/null
docker exec -i "${ENV_ARGS[@]}" -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST="$DB" "$WEB" \
  bash -c "cd /usr/src/app && bin/rails runner -" < "$SCRIPT_DIR/setup_w11_creation.rb" >"tmp/w11-page-k5/setup-w11-creation-$SLOT.log" 2>&1 || { cat "tmp/w11-page-k5/setup-w11-creation-$SLOT.log" >&2; exit 1; }
grep '^{' "tmp/w11-page-k5/setup-w11-creation-$SLOT.log" >"$SETUP"

slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=$DB"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
export CANVAS_RUST_BIN="${CANVAS_RUST_BIN:-}"
rust/scripts/rails-test-server.sh >/dev/null
rust/scripts/rust-test-server.sh >/dev/null

RAILS_URL="http://$(ip canvas-test-server-$SLOT):3000"
RUST_URL="http://$(ip canvas-rust-test-server-$SLOT):3000"
curl -sf "$RUST_URL/health_check" >/dev/null

python3 -u "$SCRIPT_DIR/w11_creation_diff.py" "$RAILS_URL" "$RUST_URL" "$SETUP"
echo "=== Gate 1 Rust log summary ==="
docker logs "canvas-rust-test-server-$SLOT" 2>&1 | sed 's/\x1b\[[0-9;]*m//g' | grep -oE 'served="[^"]+"|fallback="[^"]+"' | sort | uniq -c | sort -nr | head -15
