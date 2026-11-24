#!/usr/bin/env bash
set -euo pipefail

SLOT="${SLOT:-2}"
DB_NAME="canvas_test_${SLOT}"
PARALLEL_IDX="$((SLOT + 1))"
RAILS_CTN="canvas-test-server-${SLOT}"
RUST_CTN="canvas-rust-test-server-${SLOT}"
OUT_JSON="tmp/graphql-parity-setup-${SLOT}.json"

mkdir -p tmp

# Seed deterministic fixtures in the slot DB
docker compose run --rm -T \
  -e RAILS_ENV=test \
  -e PARALLEL_INDEX="${PARALLEL_IDX}" \
  -e CANVAS_DATABASE_TEST="${DB_NAME}" \
  -v "${PWD}/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro" \
  web bin/rails runner rust/scripts/graphql/setup.rb \
  | awk '/^\{/{p=1} p' > "${OUT_JSON}"

SINCE="$(date -u +%Y-%m-%dT%H:%M:%SZ)"

# Run HTTP diff from inside a container on the same docker network (or web container)
docker compose run --rm -T --no-deps --entrypoint python3 \
  -v "${PWD}/${OUT_JSON}:/tmp/graphql-parity-setup.json:ro" \
  web \
  rust/scripts/graphql/http_diff.py \
  "http://${RAILS_CTN}:3000" \
  "http://${RUST_CTN}:3000" \
  "/tmp/graphql-parity-setup.json"

echo "--- Rust server served breakdown since ${SINCE} ---"
docker logs --since "${SINCE}" "${RUST_CTN}" 2>&1 \
  | sed -r 's/\x1b\[[0-9;]*m//g' \
  | grep -E 'served=.*path="/api/graphql"' \
  | awk '{
      served=""; op="";
      for (i=1; i<=NF; i++) {
        if ($i ~ /^served=/) served=$i;
        if ($i ~ /^operationName=/) op=$i;
      }
      print served, op;
    }' \
  | sort | uniq -c | sort -nr

echo "--- Rust server fallbacks on /api/graphql since ${SINCE} ---"
docker logs --since "${SINCE}" "${RUST_CTN}" 2>&1 \
  | sed -r 's/\x1b\[[0-9;]*m//g' \
  | grep -E 'fallback=.*path="/api/graphql"' \
  | sed -E 's/.*fallback="([^"]+)".*/\1/' \
  | sort | uniq -c | sort -nr || true
