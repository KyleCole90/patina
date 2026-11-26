#!/usr/bin/env bash
# PeerReviewSubAssignment include_discussion_topic parity on slot SLOT (default 7).
set -euo pipefail
cd "$(dirname "$0")/../../../.."
slot=${SLOT:-7}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
out=tmp/w10-assignments; mkdir -p "$out"
docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot \
  "$web" bash -c "cd /usr/src/app && bin/rails runner rust/scripts/assignments/sub_asg/setup.rb" 2>&1 \
  | grep '^SA_FIXTURES=' | sed 's/^SA_FIXTURES=//' >"$out/sub_asg.json"
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
python3 rust/scripts/assignments/sub_asg/http_diff.py "http://$(ip canvas-test-server-$slot):3000" \
  "http://$(ip canvas-rust-test-server-$slot):3000" "$out/sub_asg.json" "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
