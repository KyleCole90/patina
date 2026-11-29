#!/usr/bin/env bash
# Gate 1 for logged-out access to public courses, on slot SLOT.
# Usage: SLOT=n CANVAS_RUST_BIN=... rust/scripts/anon/http_diff.sh
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:?}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
db_env=(-e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot)
export CANVAS_TEST_SERVER_NAME=canvas-test-server-$slot
export CANVAS_TEST_SERVER_ARGS="${db_env[*]:2} -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-$slot
export CANVAS_RUST_UPSTREAM=http://canvas-test-server-$slot:3000
export CANVAS_RUST_SERVER_ARGS="${db_env[*]:2} -e USE_OPTIMIZED_JS=true"
rust/scripts/rails-test-server.sh >/dev/null
rust/scripts/rust-test-server.sh >/dev/null
mkdir -p tmp/anon
docker exec "${db_env[@]}" "$web" bash -c "cd /usr/src/app && bin/rails runner rust/scripts/anon/setup.rb" 2>&1 | grep '^{' >tmp/anon/setup.json
since=$(date -u +%FT%TZ)
rc=0
python3 rust/scripts/anon/http_diff.py "http://$(ip canvas-test-server-$slot):3000" \
  "http://$(ip canvas-rust-test-server-$slot):3000" tmp/anon/setup.json "$@" || rc=$?
echo "=== Rust log since $since ==="
docker logs --since "$since" "canvas-rust-test-server-$slot" 2>&1 | sed 's/\x1b\[[0-9;]*m//g' |
  grep -oE '(served|fallback)="[^"]*" method=[A-Z]+ path="[^"]*"' | sed -E 's#/[0-9]+#/N#g' | sort | uniq -c | sort -rn | head -40
exit $rc
