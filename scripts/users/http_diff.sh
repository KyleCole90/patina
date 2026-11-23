#!/usr/bin/env bash
# Gate 1 (HTTP parity) for route group `users` on slot SLOT (default 14).
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:-14}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
mkdir -p tmp/users
setup=tmp/users/setup.json
setup_log=tmp/users/setup_raw.log
if ! docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot "$web" \
  bash -c "cd /usr/src/app && bin/rails runner rust/scripts/users/http_setup.rb" >"$setup_log" 2>&1; then
  cat "$setup_log" >&2
  exit 1
fi
grep '^{' "$setup_log" >"$setup"
SLOT=$slot rust/scripts/users/db.sh snap
python3 rust/scripts/users/http_diff.py \
  "http://$(ip canvas-test-server-$slot):3000" \
  "http://$(ip canvas-rust-test-server-$slot):3000" \
  "$setup" \
  "SLOT=$slot rust/scripts/users/db.sh restore" \
  "SLOT=$slot rust/scripts/users/db.sh state"
