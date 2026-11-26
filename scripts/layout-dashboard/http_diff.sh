#!/usr/bin/env bash
# Gate 1 (HTTP parity) for wave 7 layout-dashboard on slot SLOT (default 12).
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-2}
DB="canvas_test_$SLOT"
WEB=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }

mkdir -p tmp/w7-ld
SETUP=tmp/w7-ld/setup-$SLOT.json

ENV_ARGS=()
while IFS= read -r line; do
  [[ -z "$line" || "$line" == \#* ]] && continue
  ENV_ARGS+=(-e "$line")
done < rust/config/test-mode.env

docker exec canvas-lms-redis-1 redis-cli -n $((SLOT + 1)) FLUSHDB >/dev/null
docker exec -e RESTRICT="${RESTRICT:-0}" -e TOURS="${TOURS:-0}" -e CLASSIC="${CLASSIC:-0}" -e TUTORIAL="${TUTORIAL:-0}" -e RQD="${RQD:-0}" "${ENV_ARGS[@]}" -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST="$DB" "$WEB" \
  bash -c "cd /usr/src/app && bin/rails runner rust/scripts/layout-dashboard/setup.rb" >"tmp/w7-ld/setup-$SLOT.log" 2>&1 || { cat "tmp/w7-ld/setup-$SLOT.log" >&2; exit 1; }
grep '^{' "tmp/w7-ld/setup-$SLOT.log" >"$SETUP"

slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=$DB"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
export CANVAS_RUST_BIN="${CANVAS_RUST_BIN:-tmp/w7-ld/canvas-server}"
rust/scripts/rails-test-server.sh >/dev/null
rust/scripts/rust-test-server.sh >/dev/null

RAILS_URL="http://$(ip canvas-test-server-$SLOT):3000"
RUST_URL="http://$(ip canvas-rust-test-server-$SLOT):3000"
curl -sf "$RUST_URL/health_check" >/dev/null

python3 -u rust/scripts/layout-dashboard/http_diff.py "$RAILS_URL" "$RUST_URL" "$SETUP"
echo "=== Gate 1 Rust log summary ==="
docker logs "canvas-rust-test-server-$SLOT" 2>&1 | sed 's/\x1b\[[0-9;]*m//g' | grep -oE 'served="[^"]+"|fallback="[^"]+"' | sort | uniq -c | sort -nr | head -15
