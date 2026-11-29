#!/usr/bin/env bash
# Gate 1 for GET /courses/:id/external_tools/:id/resource_selection.
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:-8}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
mkdir -p /scratch/wave13-leftovers/grading-quizzes-smalls/tmp
setup=/scratch/wave13-leftovers/grading-quizzes-smalls/tmp/resource_selection.json
docker exec -i -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot "$web" \
  bash -c "cd /usr/src/app && bin/rails runner -" < rust/scripts/grading-quizzes-smalls/setup_resource_selection.rb 2>&1 | grep '^{' >"$setup"
python3 rust/scripts/grading-quizzes-smalls/http_diff_resource_selection.py "http://$(ip canvas-test-server-$slot):3000" \
  "http://$(ip canvas-rust-test-server-$slot):3000" "$setup"
