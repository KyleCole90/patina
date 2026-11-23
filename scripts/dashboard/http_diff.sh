#!/usr/bin/env bash
# Gate 1 (HTTP parity) for dashboard on slot SLOT (default 11).
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:-11}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
mkdir -p tmp/dashboard
setup=tmp/dashboard/setup.json
docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot "$web" \
  bash -c "cd /usr/src/app && bin/rails runner rust/scripts/dashboard/http_setup.rb" 2>&1 | grep '^{' >"$setup"
SLOT=$slot rust/scripts/dashboard/db.sh snap
python3 rust/scripts/dashboard/http_diff.py \
  "http://$(ip canvas-test-server-$slot):3000" \
  "http://$(ip canvas-rust-test-server-$slot):3000" \
  "$setup" \
  "SLOT=$slot rust/scripts/dashboard/db.sh restore" \
  "SLOT=$slot rust/scripts/dashboard/db.sh state"
