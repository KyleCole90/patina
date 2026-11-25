#!/usr/bin/env bash
# Gate 1 for the wave 6 graphql-rest ops: seed twin fixtures, diff each
# request against Rails and Rust, compare the rows the mutations wrote,
# then show which requests Rust served. SLOT=n picks the slot.
set -euo pipefail
cd "$(dirname "$0")/../../.."

SLOT="${SLOT:-14}"
RAILS_CTN="canvas-test-server-${SLOT}"
RUST_CTN="canvas-rust-test-server-${SLOT}"
OUT_JSON="tmp/graphql-rest-w6-setup-${SLOT}.json"
run_args=(-e RAILS_ENV=test -e "PARALLEL_INDEX=$((SLOT + 1))" -e "CANVAS_DATABASE_TEST=canvas_test_${SLOT}"
  -v "${PWD}/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro")

mkdir -p tmp
docker compose run --rm -T "${run_args[@]}" web bin/rails runner rust/scripts/graphql-rest/setup.rb \
  | awk '/^\{/{p=1} p' > "${OUT_JSON}"

SINCE="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
status=0
docker compose run --rm -T --no-deps --entrypoint python3 -v "${PWD}/${OUT_JSON}:/tmp/w6-setup.json:ro" web \
  rust/scripts/graphql-rest/http_diff.py "http://${RAILS_CTN}:3000" "http://${RUST_CTN}:3000" /tmp/w6-setup.json || status=1

echo "--- rows written by the mutations (twin a = Rails, twin b = Rust) ---"
docker compose run --rm -T "${run_args[@]}" -v "${PWD}/${OUT_JSON}:/tmp/w6-setup.json:ro" web \
  bin/rails runner rust/scripts/graphql-rest/dump.rb /tmp/w6-setup.json \
  | tee "tmp/graphql-rest-w6-rows-${SLOT}.txt" | grep -E '^(ROWS|Rows|  )'
grep -q 'ROWS DIFF' "tmp/graphql-rest-w6-rows-${SLOT}.txt" && status=1

echo "--- Rust server: served/fallback per parity case since ${SINCE} ---"
docker logs --since "${SINCE}" "${RUST_CTN}" 2>&1 | sed -r 's/\x1b\[[0-9;]*m//g' \
  | grep 'example="gql-w6-parity' | grep 'path="/api/graphql"' \
  | sed -E 's/.*served="([a-z]+)".*example="gql-w6-parity\[([^]]*\])\]".*/\1  \2/' \
  | sort | uniq -c
echo "--- Rust server: fallback reasons on /api/graphql since ${SINCE} ---"
docker logs --since "${SINCE}" "${RUST_CTN}" 2>&1 | sed -r 's/\x1b\[[0-9;]*m//g' \
  | grep -E 'fallback=.*path="/api/graphql"' | sed -E 's/.*fallback="([^"]+)".*/\1/' | sort | uniq -c | sort -nr || true
exit $status
