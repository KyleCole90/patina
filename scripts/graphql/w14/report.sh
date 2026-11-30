#!/usr/bin/env bash
# Gate 1, UpdateDiscussionEntryParticipant reportType: SLOT=5 rust/scripts/graphql/w14/report.sh
set -euo pipefail
cd "$(dirname "$0")/../../../.."
SLOT="${SLOT:-5}"
ENV=(-e RAILS_ENV=test -e "PARALLEL_INDEX=$((SLOT + 1))" -e "CANVAS_DATABASE_TEST=canvas_test_${SLOT}")
OUT="tmp/w14-report-setup-${SLOT}.json"
mkdir -p tmp
docker compose run --rm --no-deps -T "${ENV[@]}" -v "$PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro" \
  web bin/rails runner rust/scripts/graphql-discussions/setup_mut.rb | awk '/^\{/{p=1} p' > "$OUT"
docker compose run --rm --no-deps -T --entrypoint python3 -v "$PWD/$OUT:/tmp/rep.json:ro" web \
  rust/scripts/graphql/w14/report_diff.py "http://canvas-test-server-${SLOT}:3000" \
  "http://canvas-rust-test-server-${SLOT}:3000" /tmp/rep.json || true
docker compose run --rm --no-deps -T "${ENV[@]}" -v "$PWD/$OUT:/tmp/rep.json:ro" web bin/rails runner \
  rust/scripts/graphql/w14/report_verify.rb /tmp/rep.json
