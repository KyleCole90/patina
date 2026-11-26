#!/usr/bin/env bash
# Gate 1 for Rubric alignment in outcome_rollups + rubric_assessment_json style=full.
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:-13}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
mkdir -p /scratch/wave10-grading-lti
setup=/scratch/wave10-grading-lti/rubric_alignment.json
docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot "$web" \
  bash -c "cd /usr/src/app && bin/rails runner rust/scripts/grading-lti/setup_rubric_alignment.rb" 2>&1 | grep '^{' >"$setup"
python3 rust/scripts/grading-lti/http_diff_rubric_alignment.py "http://$(ip canvas-test-server-$slot):3000" \
  "http://$(ip canvas-rust-test-server-$slot):3000" "$setup"
