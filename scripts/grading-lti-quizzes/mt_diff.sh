#!/usr/bin/env bash
# Gate 1: module external tool items (LTI 1.1 launch), slot SLOT (default 12).
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-12}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
fx=$(mktemp)
docker exec -i -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT "$web" \
  bash -c "cd /usr/src/app && bin/rails runner -" < rust/scripts/grading-lti-quizzes/mt_setup.rb 2>&1 | grep '^FIXTURES=' | sed 's/^FIXTURES=//' > "$fx"
[[ -s $fx ]] || { echo "setup failed" >&2; exit 1; }
python3 -u rust/scripts/grading-lti-quizzes/mt_diff.py "http://$(ip canvas-test-server-$SLOT):3000" "http://$(ip canvas-rust-test-server-$SLOT):3000" "$fx" "canvas_test_$SLOT"
