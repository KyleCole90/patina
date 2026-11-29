#!/usr/bin/env bash
# Gate 1 for cp12 fixup items 4/5: SLOT=2 CANVAS_RUST_BIN=... esc_diff.sh
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:-2}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
slot_env="-e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot -e USE_OPTIMIZED_JS=true"
export CANVAS_TEST_SERVER_NAME=canvas-test-server-$slot CANVAS_TEST_SERVER_ARGS="$slot_env"
export CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-$slot CANVAS_RUST_UPSTREAM=http://canvas-test-server-$slot:3000
export CANVAS_RUST_SERVER_ARGS="$slot_env"
rust/scripts/rails-test-server.sh >/dev/null
rust/scripts/rust-test-server.sh >/dev/null
mkdir -p tmp/cp12-fixup
docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot "canvas-test-server-$slot" \
  bash -c "cd /usr/src/app && bin/rails runner rust/scripts/cp12-fixup/esc_setup.rb" 2>&1 | grep '^{' >tmp/cp12-fixup/esc.json
since=$(date -u +%Y-%m-%dT%H:%M:%SZ)
python3 rust/scripts/cp12-fixup/esc_diff.py "http://$(ip canvas-test-server-$slot):3000" "http://$(ip canvas-rust-test-server-$slot):3000" tmp/cp12-fixup/esc.json
docker logs --since "$since" canvas-rust-test-server-$slot 2>&1 | sed 's/\x1b\[[0-9;]*m//g' | grep -oE 'served="[a-z]+"[^ ]*|fallback="[^"]*"' | sort | uniq -c
