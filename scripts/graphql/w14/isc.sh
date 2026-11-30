#!/usr/bin/env bash
# Gate 1, CreateInboxSubmissionComment: SLOT=5 rust/scripts/graphql/w14/isc.sh
set -euo pipefail
cd "$(dirname "$0")/../../../.."
SLOT="${SLOT:-5}"
ENV=(-e RAILS_ENV=test -e "PARALLEL_INDEX=$((SLOT + 1))" -e "CANVAS_DATABASE_TEST=canvas_test_${SLOT}")
OUT="tmp/w14-isc-setup-${SLOT}.json"
mkdir -p tmp
docker compose run --rm --no-deps -T "${ENV[@]}" web bin/rails runner \
  rust/scripts/graphql/w14/isc_setup.rb | awk '/^\{/{p=1} p' > "$OUT"
docker compose run --rm --no-deps -T --entrypoint python3 -v "$PWD/$OUT:/tmp/isc.json:ro" web \
  rust/scripts/graphql/w14/isc_diff.py "http://canvas-test-server-${SLOT}:3000" \
  "http://canvas-rust-test-server-${SLOT}:3000" /tmp/isc.json || true
docker compose run --rm --no-deps -T "${ENV[@]}" -v "$PWD/$OUT:/tmp/isc.json:ro" web bin/rails runner \
  rust/scripts/graphql/w14/isc_verify.rb /tmp/isc.json
