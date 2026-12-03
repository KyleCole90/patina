#!/usr/bin/env bash
# Gate 1 for /api/lti/authorize's error pages, SLOT (default 10).
set -euo pipefail
S=$(dirname "$(readlink -f "$0")"); cd "$S/../../.."
SLOT=${SLOT:-10}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
SETUP=$( (sed '$d' rust/scripts/lti13/lt_setup.rb; cat "$S/az_setup.rb") | docker exec -i -e RAILS_ENV=test -e DISABLE_SPRING=1 \
  -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT "$web" \
  bash -c "cd /usr/src/app && bin/rails runner -" 2>&1 | grep '^{' | tail -1)
[[ -n $SETUP ]] || { echo "setup failed" >&2; exit 1; }
REDIS_DB=$((SLOT + 1)) DB=canvas_test_$SLOT python3 -u "$S/az_diff.py" \
  "http://$(ip canvas-test-server-$SLOT):3000" "http://$(ip canvas-rust-test-server-$SLOT):3000" "$SETUP"
