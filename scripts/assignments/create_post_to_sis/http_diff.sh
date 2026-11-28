#!/usr/bin/env bash
# create_post_to_sis parity on slot SLOT (default 7): responses, then the twins' DB state.
set -euo pipefail
cd "$(dirname "$0")/../../../.."
slot=${SLOT:-7}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
out=rust/target/assignments-parity; mkdir -p "$out"
runner() { docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot "$@"; }
runner "$web" bash -c "cd /usr/src/app && bin/rails runner rust/scripts/assignments/create_post_to_sis/setup.rb" 2>&1 \
  | grep '^CTZ_FIXTURES=' | sed 's/^CTZ_FIXTURES=//' >"$out/create_post_to_sis.json"
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
status=0
python3 rust/scripts/assignments/create_post_to_sis/http_diff.py "http://$(ip canvas-test-server-$slot):3000" \
  "http://$(ip canvas-rust-test-server-$slot):3000" "$out/create_post_to_sis.json" || status=1
state=$(runner -e CTZ_FIXTURES="$(cat "$out/create_post_to_sis.json")" "$web" bash -c "cd /usr/src/app && bin/rails runner rust/scripts/assignments/create_post_to_sis/verify.rb" 2>&1 | grep '^CTZ_STATE=' | sed 's/^CTZ_STATE=//')
python3 rust/scripts/assignments/quiz_lti/compare_state.py "$state" || status=1
exit $status
