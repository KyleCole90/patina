#!/usr/bin/env bash
# Gate 1 for grade passback on slot $SLOT (default 2) with $CANVAS_RUST_BIN:
# restart the Rust server on that binary (absolute path), seed gp_setup.rb, run gp_diff.py.
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-2}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
# docker compose needs the shared checkout's compose files, not a worktree's
main=$(dirname "$(git rev-parse --path-format=absolute --git-common-dir)")
(cd "$main" && CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-$SLOT CANVAS_RUST_UPSTREAM=http://canvas-test-server-$SLOT:3000 \
  CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true" rust/scripts/rust-test-server.sh | tail -1)
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
SETUP=$(docker exec -i -e RAILS_ENV=test -e DISABLE_SPRING=1 $slot_env canvas-lms-web-1 \
  bash -c "cd /usr/src/app && bin/rails runner -" < rust/scripts/lti-hits/gp_setup.rb 2>&1 | grep '^{' | tail -1)
CANVAS_DB=canvas_test_$SLOT REDIS_DB=$((SLOT + 1)) python3 -u rust/scripts/lti-hits/gp_diff.py \
  "http://$(ip canvas-test-server-$SLOT):3000" "http://$(ip canvas-rust-test-server-$SLOT):3000" "$SETUP" canvas_test_$SLOT "${@}"
