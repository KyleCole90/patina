#!/usr/bin/env bash
# Gate 1: SLOT=1 rust/scripts/graphql/w16/progress.sh (servers running)
set -euo pipefail
cd "$(git -C "$(dirname "$0")" rev-parse --path-format=absolute --git-common-dir)/.."
SLOT=${SLOT:-1}
J=tmp/w16_reviewer_${SLOT}.json
docker compose run --rm --no-deps -T -v "${W16_DIR:-$PWD/rust/scripts/graphql/w16}:/usr/src/app/rust/scripts/graphql/w16:ro" -e RAILS_ENV=test -e CANVAS_DATABASE_TEST=canvas_test_${SLOT} -e PARALLEL_INDEX=$((SLOT + 1)) \
  web bundle exec rails runner rust/scripts/graphql/w16/reviewer_setup.rb "$J" 2>&1 | grep -v "DEPRECATION\|level=warning\|Spring" || true
docker compose run --rm --no-deps -T -v "${W16_DIR:-$PWD/rust/scripts/graphql/w16}:/usr/src/app/rust/scripts/graphql/w16:ro" web python3 rust/scripts/graphql/w16/reviewer_diff.py \
  http://canvas-test-server-${SLOT}:3000 http://canvas-rust-test-server-${SLOT}:3000 "$J" \
  rust/crates/web/src/routes/graphql/ops_reads/get_student_assignment_with_reviewer.graphql 2>&1 | grep -v "level=warning"
