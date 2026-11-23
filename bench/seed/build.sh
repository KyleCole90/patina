#!/usr/bin/env bash
# Build canvas_bench once: fresh database, `db:initial_setup`, seed.rb, then a
# custom-format dump and the k6 fixtures under $BENCH_STATE. Refuses to
# overwrite an existing dump unless --force, because every run of every
# target must restore the same bytes.
set -euo pipefail
source "$(dirname "$0")/../lib.sh"

if [[ -e "$BENCH_DUMP" && "${1:-}" != "--force" ]]; then
  echo "$BENCH_DUMP exists; pass --force to rebuild it" >&2
  exit 1
fi
"$BENCH_DIR/infra.sh"
docker rm -f "$BENCH_SERVER" >/dev/null 2>&1 || true
bench_psql -c "DROP DATABASE IF EXISTS $BENCH_DB" -c "CREATE DATABASE $BENCH_DB"
# Canvas caches accounts by id in Redis; a stale cache breaks the new DB.
docker exec "$BENCH_REDIS" redis-cli FLUSHALL >/dev/null

"$BENCH_DIR/rails.sh" exec env CANVAS_LMS_ADMIN_EMAIL=admin@canvas.bench \
  CANVAS_LMS_ADMIN_PASSWORD=bench-password CANVAS_LMS_ACCOUNT_NAME="Bench University" \
  CANVAS_LMS_STATS_COLLECTION=opt_out bin/rake db:initial_setup >/dev/null
"$BENCH_DIR/rails.sh" exec env BENCH_FIXTURES_OUT=/bench-state/fixtures.json \
  BENCH_SEED_TRIAL="${BENCH_SEED_TRIAL:-}" bin/rails runner rust/bench/seed/seed.rb

bench_psql -d "$BENCH_DB" -c "VACUUM ANALYZE"
docker exec "$BENCH_PG" pg_dump -U postgres -Fc -f /bench-state/canvas_bench.dump "$BENCH_DB"
(cd "$BENCH_STATE" && sha256sum canvas_bench.dump fixtures.json >SHA256SUMS)
cat "$BENCH_STATE/SHA256SUMS"
