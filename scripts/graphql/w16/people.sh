#!/usr/bin/env bash
# Gate 1, getCoursePeopleQuery: SLOT=4 rust/scripts/graphql/w16/people.sh
set -euo pipefail
cd "$(git -C "$(dirname "$0")" rev-parse --path-format=absolute --git-common-dir)/.."
SLOT="${SLOT:-1}"
ENV=(-e RAILS_ENV=test -e "PARALLEL_INDEX=$((SLOT + 1))" -e "CANVAS_DATABASE_TEST=canvas_test_${SLOT}")
OUT="tmp/w16-people-setup-${SLOT}.json"
mkdir -p tmp
docker compose run --rm --no-deps -T -v "${W16_DIR:-$PWD/rust/scripts/graphql/w16}:/usr/src/app/rust/scripts/graphql/w16:ro" "${ENV[@]}" web bin/rails runner \
  rust/scripts/graphql/w16/people_setup.rb | awk '/^\{/{p=1} p' > "$OUT"
docker compose run --rm --no-deps -T -v "${W16_DIR:-$PWD/rust/scripts/graphql/w16}:/usr/src/app/rust/scripts/graphql/w16:ro" --entrypoint python3 -v "$PWD/$OUT:/tmp/w10cp.json:ro" web \
  rust/scripts/graphql/w16/people_diff.py "http://canvas-test-server-${SLOT}:3000" \
  "http://canvas-rust-test-server-${SLOT}:3000" /tmp/w10cp.json
