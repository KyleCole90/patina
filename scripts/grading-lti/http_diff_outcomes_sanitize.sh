#!/usr/bin/env bash
# Gate 1 for outcomes_rubrics CanvasSanitize, sis_user_id, and live_assessments align.
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:-13}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
mkdir -p /scratch/wave11-grading-lti
setup=/scratch/wave11-grading-lti/outcomes_sanitize.json
docker exec -i -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot "$web" \
  bash -c "cd /usr/src/app && bin/rails runner -" < rust/scripts/grading-lti/setup_outcomes_sanitize.rb 2>&1 | grep '^{' >"$setup"
python3 rust/scripts/grading-lti/http_diff_outcomes_sanitize.py "http://$(ip canvas-test-server-$slot):3000" \
  "http://$(ip canvas-rust-test-server-$slot):3000" "$setup"
