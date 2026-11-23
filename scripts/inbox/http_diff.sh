#!/usr/bin/env bash
# Gate 1 (HTTP parity) for inbox on slot SLOT (default 5).
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:-5}
web=${CANVAS_WEB_CONTAINER:-canvas-test-server-$slot}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
mkdir -p tmp/inbox
setup=tmp/inbox/setup.json
raw=tmp/inbox/setup_raw.log
if ! docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot "$web" \
  bash -c "cd /usr/src/app && bin/rails runner rust/scripts/inbox/http_setup.rb" >"$raw" 2>&1; then
  cat "$raw" >&2
  exit 1
fi
grep '^{' "$raw" >"$setup"
SLOT=$slot rust/scripts/inbox/db.sh snap
python3 rust/scripts/inbox/http_diff.py \
  "http://$(ip canvas-test-server-$slot):3000" \
  "http://$(ip canvas-rust-test-server-$slot):3000" \
  "$setup" \
  "SLOT=$slot rust/scripts/inbox/db.sh restore" \
  "SLOT=$slot rust/scripts/inbox/db.sh state" \
  "$slot"
