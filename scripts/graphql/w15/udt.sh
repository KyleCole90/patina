#!/usr/bin/env bash
# Gate 1, UpdateDiscussionTopic: SLOT=5 rust/scripts/graphql/w15/udt.sh
set -uo pipefail
cd "$(dirname "$0")/../../../.."
SLOT="${SLOT:-5}"
ENV=(-e RAILS_ENV=test -e "PARALLEL_INDEX=$((SLOT + 1))" -e "CANVAS_DATABASE_TEST=canvas_test_${SLOT}")
OUT="tmp/w15-udt-setup-${SLOT}.json"
mkdir -p tmp
for PHASE in ann plain; do
echo "== phase $PHASE"
docker compose run --rm --no-deps -T "${ENV[@]}" web bin/rails runner \
  rust/scripts/graphql/w15/udt_setup.rb "$PHASE" | awk '/^\{/{p=1} p' > "$OUT"
docker compose run --rm --no-deps -T -e "PHASE=$PHASE" --entrypoint python3 -v "$PWD/$OUT:/tmp/w15udt.json:ro" web \
  rust/scripts/graphql/w15/udt_diff.py "http://canvas-test-server-${SLOT}:3000" \
  "http://canvas-rust-test-server-${SLOT}:3000" /tmp/w15udt.json
docker compose run --rm --no-deps -T "${ENV[@]}" -v "$PWD/$OUT:/tmp/w15udt.json:ro" web bin/rails runner \
  rust/scripts/graphql/w15/udt_verify.rb /tmp/w15udt.json
done
