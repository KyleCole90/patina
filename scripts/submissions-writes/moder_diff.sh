#!/usr/bin/env bash
# Gate 1: speedgrader provisional comment parity on slot SLOT (default 5).
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-5}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
SETUP=$(docker compose run --rm --no-deps -T -e RAILS_ENV=test -e PARALLEL_INDEX=$((SLOT + 1)) \
  -e CANVAS_DATABASE_TEST=canvas_test_$SLOT --env-from-file rust/config/test-mode.env web \
  bundle exec rails runner rust/scripts/submissions-writes/moder_setup.rb 2>/dev/null | grep '^{' | tail -1)
python3 -u rust/scripts/submissions-writes/moder_diff.py \
  "http://$(ip canvas-test-server-$SLOT):3000" "http://$(ip canvas-rust-test-server-$SLOT):3000" "$SETUP"
