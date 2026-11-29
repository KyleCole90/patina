#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../../../.."
slot=${SLOT:-9}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
slot_env="-e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME=canvas-test-server-$slot
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-$slot
export CANVAS_RUST_UPSTREAM=http://canvas-test-server-$slot:3000
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
# a clean slot DB, so Account.default and Account.site_admin are distinct;
# the Rails server restarts so it doesn't keep the old special-account ids
rust/scripts/rails-test-server.sh --stop >/dev/null 2>&1 || true
docker exec canvas-lms-postgres-1 psql -U postgres -d "canvas_test_$slot" -q -o /dev/null -c "
DO \$\$ DECLARE tbls text;
BEGIN
  SELECT string_agg('public.' || quote_ident(tablename), ', ') INTO tbls
  FROM pg_tables
  WHERE schemaname = 'public'
    AND tablename NOT IN ('schema_migrations','ar_internal_metadata','switchman_shards','roles');
  IF tbls IS NOT NULL THEN
    EXECUTE 'TRUNCATE TABLE ' || tbls || ' CASCADE';
  END IF;
END \$\$;
"
docker exec canvas-lms-redis-1 redis-cli -n $((slot + 1)) FLUSHDB >/dev/null
rust/scripts/rails-test-server.sh >/dev/null
docker exec -e DISABLE_SPRING=1 "canvas-test-server-$slot" bin/rails runner 'Account.site_admin; Account.default; Account.ensure_dummy_root_account; Account.clear_special_account_cache!(force: true)' >/dev/null 2>&1
CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-} rust/scripts/rust-test-server.sh >/dev/null
mkdir -p tmp/w12-courses
python3 rust/scripts/courses/w12-reset/http_diff.py "$slot"
