#!/usr/bin/env bash
# Runs proof_http_worker.rb against canvas-test-server-SLOT and
# canvas-rust-test-server-SLOT on slot SLOT (default 5).
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:-5}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
rails_url="http://$(ip canvas-test-server-$slot):3000"
rust_url="http://$(ip canvas-rust-test-server-$slot):3000"

docker compose run --rm --no-deps -T \
  --env-from-file rust/config/test-mode.env \
  -e RAILS_ENV=test \
  -e DISABLE_SPRING=1 \
  -e PARALLEL_INDEX=$((slot + 1)) \
  -e CANVAS_DATABASE_TEST="canvas_test_$slot" \
  -e RAILS_URL="$rails_url" \
  -e RUST_URL="$rust_url" \
  web bin/rails runner rust/scripts/jobs_ruby/proof_http_worker.rb
