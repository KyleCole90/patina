#!/usr/bin/env bash
# Gate 1 for gradebooks#grade_summary with rubrics.
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:-13}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
mkdir -p /scratch/wave12-leftovers/grading-lti/tmp
setup=/scratch/wave12-leftovers/grading-lti/tmp/grade_summary_checkpoints.json
docker exec -i -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot "$web" \
  bash -c "cd /usr/src/app && bin/rails runner -" < rust/scripts/grading-lti/setup_grade_summary_checkpoints.rb 2>&1 | grep '^{' >"$setup"
python3 rust/scripts/grading-lti/http_diff_grade_summary_checkpoints.py "http://$(ip canvas-test-server-$slot):3000" \
  "http://$(ip canvas-rust-test-server-$slot):3000" "$setup"
