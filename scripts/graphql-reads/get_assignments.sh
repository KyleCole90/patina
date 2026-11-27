#!/usr/bin/env bash
# Gate 1 for GetAssignments on slot $SLOT (servers must be running).
set -euo pipefail
SLOT=${SLOT:-15}
J=tmp/w12_ga_${SLOT}.json
docker compose run --rm --no-deps -T -e RAILS_ENV=test -e CANVAS_DATABASE_TEST=canvas_test_${SLOT} -e PARALLEL_INDEX=$((SLOT + 1)) \
  web bundle exec rails runner rust/scripts/graphql-reads/get_assignments_setup.rb "$J"
docker compose run --rm --no-deps -T web python3 rust/scripts/graphql-reads/get_assignments_diff.py \
  http://canvas-test-server-${SLOT}:3000 http://canvas-rust-test-server-${SLOT}:3000 "$J" \
  rust/crates/web/src/routes/graphql/ops_reads/get_assignments.graphql
