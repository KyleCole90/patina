#!/usr/bin/env bash
# Gate 1: assignment updates of LTI 1.3 tool assignments (line item and
# resource link) and of a peer review assignment turned external tool. SLOT (default 3).
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-3}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
SETUP=$(docker exec -i -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT "$web" \
  bash -c "cd /usr/src/app && bin/rails runner -" < rust/scripts/lti13/au_setup.rb 2>&1 | grep '^{' | tail -1)
[[ -n $SETUP ]] || { echo "setup failed" >&2; exit 1; }
python3 -u rust/scripts/lti13/au_diff.py \
  "http://$(ip canvas-test-server-$SLOT):3000" "http://$(ip canvas-rust-test-server-$SLOT):3000" "$SETUP" "canvas_test_$SLOT"
