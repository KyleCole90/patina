#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../../../.."
SLOT="${SLOT:-7}"
NOW="${NOW:-2026-11-27T12:00:00Z}"
RAILS_IP=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "canvas-test-server-${SLOT}")
RUST_IP=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "canvas-rust-test-server-${SLOT}")
TMP=$(mktemp)
trap 'rm -f "$TMP"' EXIT
docker exec -i -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST="canvas_test_${SLOT}" canvas-lms-web-1 \
  bash -c "cd /usr/src/app && bin/rails runner -" < rust/scripts/assignments/edit_mod_prefill/setup.rb \
  | sed -n 's/^EMP_FIXTURES=//p' > "$TMP"
test -s "$TMP" || { echo "setup failed"; exit 1; }
python3 rust/scripts/assignments/edit_mod_prefill/http_diff.py "http://${RAILS_IP}:3000" "http://${RUST_IP}:3000" "$TMP" "$NOW"
