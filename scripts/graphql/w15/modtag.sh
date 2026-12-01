#!/usr/bin/env bash
# Gate 1, CreateDiscussionEntry module tags: SLOT=5 rust/scripts/graphql/w15/modtag.sh
set -euo pipefail
cd "$(dirname "$0")/../../../.."
SLOT="${SLOT:-5}"
ENV=(-e RAILS_ENV=test -e "PARALLEL_INDEX=$((SLOT + 1))" -e "CANVAS_DATABASE_TEST=canvas_test_${SLOT}")
OUT="tmp/w15-mt-setup-${SLOT}.json"
mkdir -p tmp
docker compose run --rm --no-deps -T "${ENV[@]}" web bin/rails runner \
  rust/scripts/graphql/w15/modtag_setup.rb | awk '/^\{/{p=1} p' > "$OUT"
docker compose run --rm --no-deps -T --entrypoint python3 -v "$PWD/$OUT:/tmp/w15mt.json:ro" web \
  rust/scripts/graphql/w15/modtag_diff.py "http://canvas-test-server-${SLOT}:3000" \
  "http://canvas-rust-test-server-${SLOT}:3000" /tmp/w15mt.json
docker compose run --rm --no-deps -T "${ENV[@]}" -v "$PWD/$OUT:/tmp/w15mt.json:ro" web bin/rails runner \
  rust/scripts/graphql/w15/modtag_verify.rb /tmp/w15mt.json
