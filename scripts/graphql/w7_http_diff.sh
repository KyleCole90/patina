#!/usr/bin/env bash
# Gate 1 for wave 7 graphql ops: SLOT=4 rust/scripts/graphql/w7_http_diff.sh
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT="${SLOT:-4}"
ENV=(-e RAILS_ENV=test -e "PARALLEL_INDEX=$((SLOT + 1))" -e "CANVAS_DATABASE_TEST=canvas_test_${SLOT}")
FX=$(docker compose run --rm --no-deps -T "${ENV[@]}" web \
  bundle exec rails runner rust/scripts/graphql/w7_setup.rb | grep '^{' | tail -n 1)
docker compose run --rm --no-deps -T "${ENV[@]}" \
  -e "RAILS_URL=http://canvas-test-server-${SLOT}:3000" \
  -e "RUST_URL=http://canvas-rust-test-server-${SLOT}:3000" \
  -e "FIXTURES_JSON=${FX}" web python3 rust/scripts/graphql/w7_http_diff.py
docker compose run --rm --no-deps -T "${ENV[@]}" -e "FIXTURES_JSON=${FX}" web \
  bundle exec rails runner rust/scripts/graphql/w7_verify.rb
