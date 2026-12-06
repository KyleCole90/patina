#!/usr/bin/env bash
# Gate 1 for lti-gates: run.sh SET[,SET]  (slot $SLOT, default 1; servers
# must be up: rust/scripts/lti-tail2/servers.sh). Seeds setup.rb, then diffs.
set -euo pipefail
S=$(dirname "$(readlink -f "$0")")
SLOT=${SLOT:-1}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
SETUP=$(docker exec -i -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT "$web" \
  bash -c "cd /usr/src/app && bin/rails runner -" < "$S/setup.rb" 2>&1 | grep '^{' | tail -1)
[[ -n $SETUP ]] || { echo "setup failed" >&2; exit 1; }
CANVAS_DB=canvas_test_$SLOT REDIS_DB=$((SLOT + 1)) python3 -B -u "$S/gate1.py" "$1" \
  "http://$(ip canvas-test-server-$SLOT):3000" "http://$(ip canvas-rust-test-server-$SLOT):3000" "$SETUP"
