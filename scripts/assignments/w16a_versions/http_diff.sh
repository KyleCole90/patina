#!/usr/bin/env bash
# version yaml with attachment_associations, on slot SLOT (default 5)
set -euo pipefail
cd "$(dirname "$0")/../../../.."
slot=${SLOT:-5}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
out=rust/target/assignments-parity; mkdir -p "$out"
docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot "$web" \
  bash -c "cd /usr/src/app && bin/rails runner rust/scripts/assignments/w16a_versions/setup.rb" 2>&1 \
  | grep '^W16A_FIXTURES=' | sed 's/^W16A_FIXTURES=//' >"$out/w16a.json"
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-$slot python3 rust/scripts/assignments/w16a_versions/http_diff.py \
  "http://$(ip canvas-test-server-$slot):3000" "http://$(ip canvas-rust-test-server-$slot):3000" "$out/w16a.json" "canvas_test_$slot"
