#!/usr/bin/env bash
# Gate 1 (HTTP parity) for `files-smalls` on slot SLOT (default 1).
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:-1}
mode=${1:-all}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }

slot_env="-e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME=canvas-test-server-$slot
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-$slot
export CANVAS_RUST_UPSTREAM=http://canvas-test-server-$slot:3000
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"

rust/scripts/rails-test-server.sh >/dev/null
CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-} rust/scripts/rust-test-server.sh >/dev/null

mkdir -p tmp/files-smalls
setup=tmp/files-smalls/setup.json
docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot "canvas-test-server-$slot" \
  bash -c "cd /usr/src/app && bin/rails runner rust/scripts/files-smalls/setup.rb" 2>&1 | grep '^{' >"$setup"

since=$(date -u +"%Y-%m-%dT%H:%M:%SZ")
rc=0
python3 rust/scripts/files-smalls/http_diff.py \
  "http://$(ip canvas-test-server-$slot):3000" \
  "http://$(ip canvas-rust-test-server-$slot):3000" \
  "$setup" \
  "$mode" || rc=$?
if [[ $mode == all || $mode == legacy_import ]]; then
  docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot "$web" \
    bash -c "cd /usr/src/app && bin/rails runner 'Account.site_admin.disable_feature!(:instui_for_import_page)'" >/dev/null 2>&1
  python3 rust/scripts/files-smalls/http_diff.py \
    "http://$(ip canvas-test-server-$slot):3000" \
    "http://$(ip canvas-rust-test-server-$slot):3000" \
    "$setup" \
    "legacy_import" || rc=$?
  docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot "$web" \
    bash -c "cd /usr/src/app && bin/rails runner 'Account.site_admin.enable_feature!(:instui_for_import_page)'" >/dev/null 2>&1
fi
echo "=== Rust server log (since $since) ==="
docker logs --since "$since" "canvas-rust-test-server-$slot" 2>&1 | sed 's/\x1b\[[0-9;]*m//g' | grep -E 'served=|fallback=' | tail -50
exit $rc
