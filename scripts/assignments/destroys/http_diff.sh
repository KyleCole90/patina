#!/usr/bin/env bash
# assignment and group destroy parity on slot SLOT (default 7): responses, then DB state.
set -euo pipefail
cd "$(dirname "$0")/../../../.."
slot=${SLOT:-7}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
out=rust/target/assignments-parity; mkdir -p "$out"
runner() { docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot "$@"; }
runner "$web" bash -c "cd /usr/src/app && bin/rails runner rust/scripts/assignments/destroys/setup.rb" 2>&1 \
  | grep '^DST_FIXTURES=' | sed 's/^DST_FIXTURES=//' >"$out/destroys.json"
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
status=0
python3 rust/scripts/assignments/destroys/http_diff.py "http://$(ip canvas-test-server-$slot):3000" \
  "http://$(ip canvas-rust-test-server-$slot):3000" "$out/destroys.json" || status=1
state=$(runner -e DST_FIXTURES="$(cat "$out/destroys.json")" "$web" bash -c "cd /usr/src/app && bin/rails runner rust/scripts/assignments/destroys/verify.rb" 2>&1 | grep '^DST_STATE=' | sed 's/^DST_STATE=//')
python3 rust/scripts/assignments/destroys/compare_state.py "$state" || status=1
exit $status
