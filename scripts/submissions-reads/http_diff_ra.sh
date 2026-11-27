#!/usr/bin/env bash
# Gate 1 for rubric_assessments#create (peer_review, self_assessment, learning_outcome_results, use_for_grading) on slot SLOT (default 6).
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-6}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
SETUP=$(docker compose run --rm --no-deps -T -e RAILS_ENV=test -e PARALLEL_INDEX=$((SLOT + 1)) \
  -e CANVAS_DATABASE_TEST=canvas_test_$SLOT web \
  bundle exec rails runner rust/scripts/submissions-reads/setup_ra.rb | grep '^{' | tail -1)
python3 -u rust/scripts/submissions-reads/http_diff_ra.py \
  "http://$(ip canvas-test-server-$SLOT):3000" "http://$(ip canvas-rust-test-server-$SLOT):3000" "$SETUP" "canvas_test_$SLOT"
