#!/usr/bin/env bash
# Gate 1, graded CreateDiscussionEntry (attachments, group child topics): SLOT=6 rust/scripts/graphql-discussions/entry_graded.sh
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT="${SLOT:-6}"
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-rust/target/w13-graphql-discussions/canvas-server}
rust/scripts/rails-test-server.sh >/dev/null
rust/scripts/rust-test-server.sh >/dev/null
ENV=(-e RAILS_ENV=test -e "PARALLEL_INDEX=$((SLOT + 1))" -e "CANVAS_DATABASE_TEST=canvas_test_${SLOT}")
OUT="tmp/w13-ceg-setup-${SLOT}.json"
mkdir -p tmp
docker compose run --rm --no-deps -T "${ENV[@]}" web bin/rails runner \
  rust/scripts/graphql-discussions/entry_graded_setup.rb | awk '/^\{/{p=1} p' > "$OUT"
log_start=$(docker logs "$CANVAS_RUST_SERVER_NAME" 2>&1 | wc -l)
status=0
docker compose run --rm --no-deps -T --entrypoint python3 -v "$PWD/$OUT:/tmp/w11ce.json:ro" web \
  rust/scripts/graphql-discussions/entry_graded_diff.py "http://canvas-test-server-${SLOT}:3000" \
  "http://canvas-rust-test-server-${SLOT}:3000" /tmp/w11ce.json || status=$?
docker compose run --rm --no-deps -T "${ENV[@]}" -v "$PWD/$OUT:/tmp/w11ce.json:ro" web bin/rails runner \
  rust/scripts/graphql-discussions/entry_graded_verify.rb /tmp/w11ce.json || status=$?
docker logs "$CANVAS_RUST_SERVER_NAME" 2>&1 | tail -n +"$((log_start + 1))" | sed 's/\x1b\[[0-9;]*m//g' |
  grep -oE 'served="[a-z]+"|fallback="[^"]*"' | sort | uniq -c
exit "$status"
