#!/usr/bin/env bash
# Rubric long_description parity. SLOT=n PRECISE=0|1 rust/scripts/user-content/http_diff.sh
set -euo pipefail
SLOT=${SLOT:-17}
SETUP=$(mktemp /tmp/uc-setup.XXXXXX.json)
trap 'rm -f "$SETUP"' EXIT
docker compose run --rm --no-deps -T -e RAILS_ENV=test -e DISABLE_SPRING=1 -e CANVAS_DATABASE_TEST="canvas_test_$SLOT" \
  -e PARALLEL_INDEX=$((SLOT + 1)) -e PRECISE="${PRECISE:-0}" \
  web bundle exec rails runner rust/scripts/user-content/setup_rubric.rb | tail -n 1 > "$SETUP"
start=$(date -u +%FT%TZ)
rc=0
docker compose run --rm --no-deps -T -e FULL=${FULL:-} -v "$SETUP:/tmp/setup.json:ro" web \
  python3 /usr/src/app/rust/scripts/user-content/http_diff_rubric.py \
  "http://canvas-test-server-$SLOT:3000" "http://canvas-rust-test-server-$SLOT:3000" /tmp/setup.json || rc=$?
echo "--- rust fallbacks since $start"
docker logs --since "$start" "canvas-rust-test-server-$SLOT" 2>&1 | sed 's/\x1b\[[0-9;]*m//g' | grep -oE '(fallback|served)="[^"]*"' | sort | uniq -c || true
exit $rc
