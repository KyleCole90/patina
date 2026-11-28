#!/usr/bin/env bash
# assignments API order_by=due_at parity on slot SLOT (default 7).
set -euo pipefail
cd "$(dirname "$0")/../../../.."
slot=${SLOT:-7}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
out=rust/target/assignments-parity; mkdir -p "$out"
docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot \
  "$web" bash -c "cd /usr/src/app && bin/rails runner rust/scripts/assignments/api_order_due_at/setup.rb" 2>&1 \
  | grep '^AOD_FIXTURES=' | sed 's/^AOD_FIXTURES=//' >"$out/api_order_due_at.json"
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
python3 rust/scripts/assignments/api_order_due_at/http_diff.py "http://$(ip canvas-test-server-$slot):3000" \
  "http://$(ip canvas-rust-test-server-$slot):3000" "$out/api_order_due_at.json"
