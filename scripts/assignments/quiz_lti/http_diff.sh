#!/usr/bin/env bash
# quiz_lti parity on slot SLOT (default 7): responses, then the twins' DB state.
set -euo pipefail
cd "$(dirname "$0")/../../../.."
slot=${SLOT:-7}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
out=rust/target/assignments-parity; mkdir -p "$out"
runner() { docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot "$@"; }
runner "$web" bash -c "cd /usr/src/app && bin/rails runner rust/scripts/assignments/quiz_lti/setup.rb" 2>&1 \
  | grep '^QLT_FIXTURES=' | sed 's/^QLT_FIXTURES=//' >"$out/quiz_lti.json"
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
status=0
python3 rust/scripts/assignments/quiz_lti/http_diff.py "http://$(ip canvas-test-server-$slot):3000" \
  "http://$(ip canvas-rust-test-server-$slot):3000" "$out/quiz_lti.json" || status=1
state=$(runner -e QLT_FIXTURES="$(cat "$out/quiz_lti.json")" "$web" bash -c "cd /usr/src/app && bin/rails runner rust/scripts/assignments/quiz_lti/verify.rb" 2>&1 | grep '^QLT_STATE=' | sed 's/^QLT_STATE=//')
python3 rust/scripts/assignments/quiz_lti/compare_state.py "$state" || status=1
exit $status
