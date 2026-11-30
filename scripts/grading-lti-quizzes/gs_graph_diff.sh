#!/usr/bin/env bash
# Gate 1: grade summary score details graphs (admin view with and without statistics), slot SLOT (default 12).
set -uo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-12}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
SETUP=$(docker exec -i -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT "$web" \
  bash -c "cd /usr/src/app && bin/rails runner -" < rust/scripts/grading-lti-quizzes/gs_graph_setup.rb 2>&1 | grep '^{' | tail -1)
[[ -n $SETUP ]] || { echo "setup failed" >&2; exit 1; }
run() { docker exec -i -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT "$web" \
  bash -c "cd /usr/src/app && bin/rails runner '$1'" >/dev/null 2>&1; }
diff() { python3 -u rust/scripts/grading-lti-quizzes/gs_graph_diff.py \
  "http://$(ip canvas-test-server-$SLOT):3000" "http://$(ip canvas-rust-test-server-$SLOT):3000" "$SETUP"; }
echo "legacy graph"; diff; a=$?
# enhanced_grade_statistics (site admin): median and quartile boxes
run 'Account.site_admin.enable_feature!(:enhanced_grade_statistics)'
echo "enhanced statistics"; diff; b=$?
run 'Account.site_admin.disable_feature!(:enhanced_grade_statistics)'
exit $((a + b))
