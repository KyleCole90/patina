#!/usr/bin/env bash
# Gate 1 for lti-reg-writes: run.sh SET[,SET]  (slot $SLOT, default 2; servers
# must be up: SLOT=2 rust/scripts/lti-tail2/servers.sh BIN, from the shared
# checkout). Seeds setup.rb (env SA_ON, NEXT, INHERIT, UNBIND pass through), then diffs.
set -euo pipefail
S=$(dirname "$(readlink -f "$0")")
SLOT=${SLOT:-2}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
SETUP=$(docker exec -i -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT \
  -e IMS_CASES="${IMS_CASES:-0}" -e SA_ON="${SA_ON:-0}" -e NEXT="${NEXT:-0}" -e INHERIT="${INHERIT:-0}" -e UNBIND="${UNBIND:-0}" -e B3="${B3:-0}" "$web" \
  bash -c "cd /usr/src/app && bin/rails runner -" < "$S/setup.rb" 2>&1 | grep '^{' | tail -1)
[[ -n $SETUP ]] || { echo "setup failed" >&2; exit 1; }
# setup may recreate Site Admin or the default key: empty the Rails
# server's special-account caches so its tokens resolve
docker exec "canvas-test-server-$SLOT" curl -fs -m 30 -o /dev/null -H 'X-Canvas-Test-Reset: 1' http://localhost:3000/health_check
CANVAS_DB=canvas_test_$SLOT REDIS_DB=$((SLOT + 1)) CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-$SLOT python3 -B -u "$S/gate1.py" "$1" \
  "http://$(ip canvas-test-server-$SLOT):3000" "http://$(ip canvas-rust-test-server-$SLOT):3000" "$SETUP"
