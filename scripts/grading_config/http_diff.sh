#!/usr/bin/env bash
# HTTP parity gate for grading-config: builds the world in slot SLOT's DB
# (default 5), then diffs Rails and Rust on it. Needs both slot servers up
# (rails-test-server.sh, rust-test-server.sh with the slot's env). Empties
# the slot DB, so run it only when no spec run uses the slot.
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:-5}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
mkdir -p rust/target/grading-config
setup=rust/target/grading-config/setup.json
docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot "$web" \
  bash -c "cd /usr/src/app && bin/rails runner rust/scripts/grading_config/http_setup.rb" 2>&1 | grep '^{' >"$setup"
SLOT=$slot rust/scripts/grading_config/db.sh snap
python3 rust/scripts/grading_config/http_diff.py "http://$(ip canvas-test-server-$slot):3000" \
  "http://$(ip canvas-rust-test-server-$slot):3000" "$setup" "SLOT=$slot rust/scripts/grading_config/db.sh restore"
