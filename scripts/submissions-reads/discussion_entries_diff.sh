#!/usr/bin/env bash
# Gate 1: discussion_entries in submission JSON on slot SLOT (default 2).
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-2}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
SETUP=$(docker compose run --rm --no-deps -T -e RAILS_ENV=test -e PARALLEL_INDEX=$((SLOT + 1)) \
  -e CANVAS_DATABASE_TEST=canvas_test_$SLOT web \
  bundle exec rails runner rust/scripts/submissions-reads/discussion_entries_setup.rb | grep '^{' | tail -1)
python3 -u rust/scripts/submissions-reads/discussion_entries_diff.py \
  "http://$(ip canvas-test-server-$SLOT):3000" "http://$(ip canvas-rust-test-server-$SLOT):3000" "$SETUP"
