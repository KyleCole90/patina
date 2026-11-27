#!/usr/bin/env bash
set -euo pipefail
SLOT="${SLOT:-4}"
RAILS_URL="${RAILS_URL:-http://canvas-test-server-${SLOT}:3000}"
RUST_URL="${RUST_URL:-http://canvas-rust-test-server-${SLOT}:3000}"
SETUP_JSON="tmp/w11_student_comments_${SLOT}.json"

docker compose run --rm --no-deps -T -e RAILS_ENV=test -e CANVAS_DATABASE_TEST="canvas_test_${SLOT}" -e PARALLEL_INDEX="$((SLOT + 1))" \
  web bundle exec rails runner rust/scripts/graphql/w11/student_comments_setup.rb "$SETUP_JSON"
docker compose run --rm --no-deps -T web python3 rust/scripts/graphql/w11/student_comments_diff.py "$RAILS_URL" "$RUST_URL" "$SETUP_JSON"
