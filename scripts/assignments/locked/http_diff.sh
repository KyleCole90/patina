#!/usr/bin/env bash
# assignments#show locked parity on slot SLOT (default 7). Servers must be up.
set -euo pipefail
cd "$(dirname "$0")/../../../.."
slot=${SLOT:-7}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
out=tmp/w8-assignments; mkdir -p "$out"
docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot \
  "$web" bash -c "cd /usr/src/app && bin/rails runner rust/scripts/assignments/locked/setup.rb" 2>&1 \
  | grep '^LK_FIXTURES=' | sed 's/^LK_FIXTURES=//' >"$out/locked.json"
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
python3 rust/scripts/assignments/locked/http_diff.py "http://$(ip canvas-test-server-$slot):3000" \
  "http://$(ip canvas-rust-test-server-$slot):3000" "$out/locked.json" "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
