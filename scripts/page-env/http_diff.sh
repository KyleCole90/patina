#!/usr/bin/env bash
# Gate 1 key-by-key ENV + INST + DOM parity diff for page-env helpers &
# wiki_pages HTML actions on slot SLOT (default 2).
# Usage: SLOT=2 rust/scripts/page-env/http_diff.sh [--seed]
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:-2}
rails=canvas-test-server-$slot
rust=canvas-rust-test-server-$slot
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
CANVAS_TEST_SERVER_NAME=$rails \
  CANVAS_TEST_SERVER_ARGS="-e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot -e USE_OPTIMIZED_JS=true $mounts" \
  rust/scripts/rails-test-server.sh >/dev/null
CANVAS_RUST_SERVER_NAME=$rust CANVAS_RUST_UPSTREAM=http://$rails:3000 \
  CANVAS_RUST_SERVER_ARGS="-e CANVAS_DATABASE_TEST=canvas_test_$slot -e USE_OPTIMIZED_JS=true" \
  rust/scripts/rust-test-server.sh >/dev/null
setup=$(mktemp)
trap 'rm -f "$setup"' EXIT
docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot "$rails" \
  bin/rails runner rust/scripts/page-env/setup.rb 2>&1 | grep '^{' | tail -1 >"$setup"
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
python3 -I rust/scripts/page-env/http_diff.py "http://$(ip "$rails"):3000" "http://$(ip "$rust"):3000" "$setup" "$@"
