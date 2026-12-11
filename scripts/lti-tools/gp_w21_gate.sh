#!/usr/bin/env bash
# Gate 1 for wave 21 grade_passback on slot $SLOT (default 3) with $CANVAS_RUST_BIN.
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-3}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
main=$(dirname "$(git rev-parse --path-format=absolute --git-common-dir)")
(cd "$main" && CANVAS_TEST_SERVER_NAME=canvas-test-server-$SLOT \
  CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $main/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log" \
  rust/scripts/rails-test-server.sh >/dev/null)
(cd "$main" && CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-$SLOT CANVAS_RUST_UPSTREAM=http://canvas-test-server-$SLOT:3000 \
  CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $main/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro" \
  rust/scripts/rust-test-server.sh | tail -1)
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
SETUP=$(docker exec -i -e DISABLE_SPRING=1 canvas-test-server-$SLOT \
  bundle exec rails runner - < rust/scripts/lti-hits/gp_setup.rb 2>&1 | grep '^{' | tail -1)
curl -sS -H 'X-Canvas-Test-Reset: 1' "http://$(ip canvas-test-server-$SLOT):3000/" >/dev/null 2>&1 || true
CANVAS_DB=canvas_test_$SLOT REDIS_DB=$((SLOT + 1)) python3 -B -u rust/scripts/lti-tools/gp_w21_diff.py \
  "http://$(ip canvas-test-server-$SLOT):3000" "http://$(ip canvas-rust-test-server-$SLOT):3000" "$SETUP" canvas_test_$SLOT
