#!/usr/bin/env bash
# Gate 1 (HTTP parity) for polls-ai on slot SLOT (default 4).
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:-4}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
mkdir -p tmp/polls-ai
setup=tmp/polls-ai/setup.json
docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot "$web" \
  bash -c "cd /usr/src/app && bin/rails runner rust/scripts/polls-ai/http_setup.rb" 2>&1 | grep '^{' >"$setup"
SLOT=$slot rust/scripts/polls-ai/db.sh snap
python3 rust/scripts/polls-ai/http_diff.py \
  "http://$(ip canvas-test-server-$slot):3000" \
  "http://$(ip canvas-rust-test-server-$slot):3000" \
  "$setup" \
  "SLOT=$slot rust/scripts/polls-ai/db.sh restore" \
  "SLOT=$slot rust/scripts/polls-ai/db.sh state"
