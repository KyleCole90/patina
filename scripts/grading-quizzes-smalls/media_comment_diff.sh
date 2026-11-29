#!/usr/bin/env bash
# Gate 1: submission comment media_comment parity on slot SLOT (default 8).
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-8}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
SETUP=$(docker exec -i -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT "$web" \
  bash -c "cd /usr/src/app && bin/rails runner -" < rust/scripts/grading-quizzes-smalls/media_comment_setup.rb 2>/dev/null | grep '^{' | tail -1)
python3 -u rust/scripts/grading-quizzes-smalls/media_comment_diff.py \
  "http://$(ip canvas-test-server-$SLOT):3000" "http://$(ip canvas-rust-test-server-$SLOT):3000" "$SETUP"
