#!/usr/bin/env bash
# Gate 1, UpdateDiscussionTopic group categories: SLOT=4 rust/scripts/graphql/w12/gcupdate.sh
set -uo pipefail
cd "$(dirname "$0")/../../../.."
SLOT="${SLOT:-4}"
ENV=(-e RAILS_ENV=test -e "PARALLEL_INDEX=$((SLOT + 1))" -e "CANVAS_DATABASE_TEST=canvas_test_${SLOT}")
OUT="tmp/w12-gu-setup-${SLOT}.json"
mkdir -p tmp
docker compose run --rm --no-deps -T "${ENV[@]}" web bin/rails runner \
  rust/scripts/graphql/w12/gcupdate_setup.rb | awk '/^\{/{p=1} p' > "$OUT"
docker compose run --rm --no-deps -T --entrypoint python3 -v "$PWD/$OUT:/tmp/w12gu.json:ro" web \
  rust/scripts/graphql/w12/gcupdate_diff.py "http://canvas-test-server-${SLOT}:3000" \
  "http://canvas-rust-test-server-${SLOT}:3000" /tmp/w12gu.json
docker compose run --rm --no-deps -T "${ENV[@]}" -v "$PWD/$OUT:/tmp/w12gu.json:ro" web bin/rails runner \
  rust/scripts/graphql/w12/gcupdate_verify.rb /tmp/w12gu.json
