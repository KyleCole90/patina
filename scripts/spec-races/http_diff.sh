#!/usr/bin/env bash
# Gate 1 for the removed "V2 reload 500ms debounce" fallbacks, on slot SLOT.
# CANVAS_RUST_BIN picks the Rust binary, as for rust-test-server.sh.
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:?set SLOT}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
slot_env="-e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot"
export CANVAS_TEST_SERVER_NAME=canvas-test-server-$slot
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-$slot
export CANVAS_RUST_UPSTREAM=http://canvas-test-server-$slot:3000
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
rust/scripts/rails-test-server.sh >/dev/null
rust/scripts/rust-test-server.sh >/dev/null
mkdir -p tmp/spec-races
setup=tmp/spec-races/setup.json
docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot "$web" \
  bash -c "cd /usr/src/app && bin/rails runner rust/scripts/spec-races/setup.rb" 2>&1 | grep '^{' >"$setup"
since=$(date -u +"%Y-%m-%dT%H:%M:%SZ")
rc=0
python3 rust/scripts/spec-races/http_diff.py "http://$(ip canvas-test-server-$slot):3000" \
  "http://$(ip canvas-rust-test-server-$slot):3000" "$setup" || rc=$?
echo "=== Rust server log since $since ==="
docker logs --since "$since" "canvas-rust-test-server-$slot" 2>&1 | sed 's/\x1b\[[0-9;]*m//g' |
  grep -oE 'served="[a-z]+" method=[A-Z]+ path="[^"]*"( status=[0-9]+)?|reason="[^"]*"' | sort | uniq -c
exit $rc
