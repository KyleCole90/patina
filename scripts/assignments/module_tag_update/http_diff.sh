#!/usr/bin/env bash
# Module-tag assignment write parity on slot SLOT (default 7): responses, then DB state.
set -euo pipefail
cd "$(dirname "$0")/../../../.."
slot=${SLOT:-7}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
out=rust/target/assignments-parity; mkdir -p "$out"
runner() { docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot "$@"; }
runner "$web" bash -c "cd /usr/src/app && bin/rails runner rust/scripts/assignments/module_tag_update/setup.rb" 2>&1 \
  | grep '^MTU_FIXTURES=' | sed 's/^MTU_FIXTURES=//' >"$out/module_tag_update.json"
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
status=0
python3 rust/scripts/assignments/module_tag_update/http_diff.py "http://$(ip canvas-test-server-$slot):3000" \
  "http://$(ip canvas-rust-test-server-$slot):3000" "$out/module_tag_update.json" || status=1
state=$(runner -e MTU_FIXTURES="$(cat "$out/module_tag_update.json")" "$web" bash -c "cd /usr/src/app && bin/rails runner rust/scripts/assignments/module_tag_update/verify.rb" 2>&1 | grep '^MTU_STATE=' | sed 's/^MTU_STATE=//')
python3 rust/scripts/assignments/module_tag_update/compare_state.py "$state" || status=1
exit $status
