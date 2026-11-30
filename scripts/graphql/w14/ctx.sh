#!/usr/bin/env bash
# Gate 1, CreateConversation concluded and context recipients: SLOT=5 rust/scripts/graphql/w14/ctx.sh
set -euo pipefail
cd "$(dirname "$0")/../../../.."
SLOT="${SLOT:-5}"
ENV=(-e RAILS_ENV=test -e "PARALLEL_INDEX=$((SLOT + 1))" -e "CANVAS_DATABASE_TEST=canvas_test_${SLOT}")
OUT="tmp/w14-ctx-setup-${SLOT}.json"
mkdir -p tmp
docker compose run --rm --no-deps -T "${ENV[@]}" web bin/rails runner \
  rust/scripts/graphql/w14/ctx_setup.rb | awk '/^\{/{p=1} p' > "$OUT"
docker compose run --rm --no-deps -T --entrypoint python3 -v "$PWD/$OUT:/tmp/w12cv.json:ro" web \
  rust/scripts/graphql/w14/ctx_diff.py "http://canvas-test-server-${SLOT}:3000" \
  "http://canvas-rust-test-server-${SLOT}:3000" /tmp/w12cv.json || true
docker compose run --rm --no-deps -T "${ENV[@]}" -v "$PWD/$OUT:/tmp/w12cv.json:ro" web bin/rails runner \
  rust/scripts/graphql/w14/ctx_verify.rb /tmp/w12cv.json || true
