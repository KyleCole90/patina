#!/usr/bin/env bash
# Gate 1 (HTTP parity) for the `courses` route group on slot SLOT (default 13).
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-13}
DB="canvas_test_$SLOT"
WEB=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }

mkdir -p tmp/courses
SETUP=tmp/courses/setup-$SLOT.json
DUMP=tmp/courses/snap-$SLOT.sql

# Clean DB & flush slot Redis
docker exec canvas-lms-postgres-1 psql -U postgres -d "$DB" -q -o /dev/null -c "
DO \$\$ DECLARE tbls text;
BEGIN
  SELECT string_agg('public.' || quote_ident(tablename), ', ') INTO tbls
  FROM pg_tables
  WHERE schemaname = 'public'
    AND tablename NOT IN ('schema_migrations','ar_internal_metadata','switchman_shards','roles');
  IF tbls IS NOT NULL THEN
    EXECUTE 'TRUNCATE TABLE ' || tbls || ' RESTART IDENTITY CASCADE';
  END IF;
END \$\$;
"
docker exec canvas-lms-redis-1 redis-cli -n $((SLOT + 1)) FLUSHDB >/dev/null

# Seed via rails runner with test-mode.env (so access_token ENCRYPTION_KEY matches the test servers)
ENV_ARGS=()
while IFS= read -r line; do
  [[ -z "$line" || "$line" == \#* ]] && continue
  ENV_ARGS+=(-e "$line")
done < rust/config/test-mode.env

docker exec "${ENV_ARGS[@]}" -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST="$DB" "$WEB" \
  bash -c "cd /usr/src/app && bin/rails runner rust/scripts/courses/setup.rb" >"tmp/courses/setup-$SLOT.log" 2>&1 || { cat "tmp/courses/setup-$SLOT.log" >&2; exit 1; }
grep '^{' "tmp/courses/setup-$SLOT.log" >"$SETUP"

slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=$DB"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
export CANVAS_RUST_BIN="${CANVAS_RUST_BIN:-tmp/courses/canvas-server}"
rust/scripts/rails-test-server.sh >/dev/null
rust/scripts/rust-test-server.sh >/dev/null

RAILS_URL="http://$(ip canvas-test-server-$SLOT):3000"
RUST_URL="http://$(ip canvas-rust-test-server-$SLOT):3000"

python3 -u rust/scripts/courses/http_diff.py "$RAILS_URL" "$RUST_URL" "$SETUP"
