#!/usr/bin/env bash
# Discussion sub_assignment serializer + calendar_events parity on slot SLOT (default 7).
set -euo pipefail
cd "$(dirname "$0")/../../../.."
slot=${SLOT:-7}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
out=tmp/w11-assignments; mkdir -p "$out"
docker exec -i -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot \
  "$web" bash -c "cd /usr/src/app && bin/rails runner -" < rust/scripts/assignments/discussion_sub_asg/setup.rb 2>&1 \
  | grep '^DSA_FIXTURES=' | sed 's/^DSA_FIXTURES=//' >"$out/discussion_sub_asg.json"
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
python3 rust/scripts/assignments/discussion_sub_asg/http_diff.py "http://$(ip canvas-test-server-$slot):3000" \
  "http://$(ip canvas-rust-test-server-$slot):3000" "$out/discussion_sub_asg.json" "2026-03-05T12:00:00Z"
