#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:-11}
rails=canvas-test-server-$slot
rust=canvas-rust-test-server-$slot
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
CANVAS_TEST_SERVER_NAME=$rails \
  CANVAS_TEST_SERVER_ARGS="-e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot -e USE_OPTIMIZED_JS=true $mounts" \
  rust/scripts/rails-test-server.sh >/dev/null
CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-tmp/canvas-server-$slot} \
  CANVAS_RUST_SERVER_NAME=$rust CANVAS_RUST_UPSTREAM=http://$rails:3000 \
  CANVAS_RUST_SERVER_ARGS="-e CANVAS_DATABASE_TEST=canvas_test_$slot -e USE_OPTIMIZED_JS=true" \
  rust/scripts/rust-test-server.sh >/dev/null
setup=$(mktemp)
trap 'rm -f "$setup"' EXIT
docker exec -e DISABLE_SPRING=1 "$rails" bin/rails runner rust/scripts/users-accounts/setup.rb 2>/dev/null \
  | grep '^GATE1_JSON:' | tail -1 | sed 's/^GATE1_JSON://' >"$setup"
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
curl -sf "http://$(ip "$rust"):3000/health_check" >/dev/null
python3 -I rust/scripts/users-accounts/http_diff.py "http://$(ip "$rails"):3000" "http://$(ip "$rust"):3000" "$setup" "$@"
