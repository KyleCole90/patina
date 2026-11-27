#!/usr/bin/env bash
# Gate 1, collaborations#destroy: SLOT=18 CANVAS_RUST_BIN=... rust/scripts/groups-collab/w12/collab_diff.sh
set -euo pipefail
cd "$(dirname "$0")/../../../.."
slot=${SLOT:-18}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
slot_env="-e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot -e USE_OPTIMIZED_JS=true"
export CANVAS_TEST_SERVER_NAME=canvas-test-server-$slot CANVAS_TEST_SERVER_ARGS="$slot_env"
export CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-$slot CANVAS_RUST_UPSTREAM=http://canvas-test-server-$slot:3000
export CANVAS_RUST_SERVER_ARGS="$slot_env"
rust/scripts/rails-test-server.sh >/dev/null
rust/scripts/rust-test-server.sh >/dev/null
name=${DIFF_NAME:-collab}
mkdir -p tmp/w12-gc
docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot "canvas-test-server-$slot" \
  bash -c "cd /usr/src/app && bin/rails runner rust/scripts/groups-collab/w12/${name}_setup.rb" 2>&1 | grep '^{' >tmp/w12-gc/$name.json
since=$(date -u +%Y-%m-%dT%H:%M:%SZ)
rc=0
python3 rust/scripts/groups-collab/w12/${name}_diff.py "http://$(ip canvas-test-server-$slot):3000" "http://$(ip canvas-rust-test-server-$slot):3000" tmp/w12-gc/$name.json "$slot" || rc=$?
echo "=== rust log ==="
docker logs --since "$since" canvas-rust-test-server-$slot 2>&1 | sed 's/\x1b\[[0-9;]*m//g' | grep -E 'served=|fallback=' | sed 's/.*INFO //' | cut -c1-200 | tail -30
exit $rc
