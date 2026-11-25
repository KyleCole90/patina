#!/usr/bin/env bash
# Blueprint master_course_status parity on slot SLOT (default 7).
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:-7}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
out=rust/target/assignments-parity; mkdir -p "$out"
docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot \
  "$web" bash -c "cd /usr/src/app && bin/rails runner rust/scripts/assignments/setup_blueprint.rb" 2>&1 \
  | grep '^BP_FIXTURES=' | sed 's/^BP_FIXTURES=//' >"$out/blueprint.json"
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
python3 rust/scripts/assignments/http_diff_blueprint.py "http://$(ip canvas-test-server-$slot):3000" \
  "http://$(ip canvas-rust-test-server-$slot):3000" "$out/blueprint.json"
