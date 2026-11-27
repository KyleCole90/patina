#!/usr/bin/env bash
# Gate 1, Update/Delete/Restore entry mutations: SLOT=4 rust/scripts/graphql/w11/entry_muts.sh
set -euo pipefail
cd "$(dirname "$0")/../../../.."
SLOT="${SLOT:-4}"
ENV=(-e RAILS_ENV=test -e "PARALLEL_INDEX=$((SLOT + 1))" -e "CANVAS_DATABASE_TEST=canvas_test_${SLOT}")
OUT="tmp/w10-em-setup-${SLOT}.json"
mkdir -p tmp
docker compose run --rm --no-deps -T "${ENV[@]}" web bin/rails runner \
  rust/scripts/graphql/w11/entry_muts_setup.rb | awk '/^\{/{p=1} p' > "$OUT"
docker compose run --rm --no-deps -T --entrypoint python3 -v "$PWD/$OUT:/tmp/w10em.json:ro" web \
  rust/scripts/graphql/w11/entry_muts_diff.py "http://canvas-test-server-${SLOT}:3000" \
  "http://canvas-rust-test-server-${SLOT}:3000" /tmp/w10em.json
docker compose run --rm --no-deps -T "${ENV[@]}" -v "$PWD/$OUT:/tmp/w10em.json:ro" web bin/rails runner \
  rust/scripts/graphql/w11/entry_muts_verify.rb /tmp/w10em.json
