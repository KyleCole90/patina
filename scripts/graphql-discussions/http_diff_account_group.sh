#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-6}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-rust/target/w13-graphql-discussions/canvas-server}

rails_env=$(rust/scripts/rails-test-server.sh | tail -1)
rust_env=$(rust/scripts/rust-test-server.sh | tail -1)
rails_url=${rails_env#CANVAS_EXTERNAL_SERVER=}
rust_url=${rust_env#CANVAS_EXTERNAL_SERVER=}

setup_json=/tmp/gd-acctgroup-setup-$SLOT.json
docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST="canvas_test_$SLOT" \
  canvas-lms-web-1 bash -c "cd /usr/src/app && bin/rails runner rust/scripts/graphql-discussions/setup_account_group.rb" \
  2>&1 | tee /tmp/gd-acctgroup-setup-$SLOT.log | grep -v -e 'DEPRECATION WARNING' -e 'level=warning' | grep '^{' > "$setup_json"

log_start=$(docker logs "$CANVAS_RUST_SERVER_NAME" 2>&1 | wc -l)
docker exec -i -e CANVAS_DATABASE_TEST="canvas_test_$SLOT" canvas-lms-web-1 python3 /usr/src/app/rust/scripts/graphql-discussions/http_diff_account_group.py "$rails_url" "$rust_url" - "$@" < "$setup_json" || status=$?
# gate 3: what Rust served for these requests
docker logs "$CANVAS_RUST_SERVER_NAME" 2>&1 | tail -n +"$((log_start + 1))" | sed 's/\x1b\[[0-9;]*m//g' |
  grep -oE 'served="[a-z]+"|fallback="[^"]*"' | sort | uniq -c
exit "${status:-0}"
