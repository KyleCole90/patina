#!/usr/bin/env bash
# Gate 1: HTTP parity for item_sequence with Mastery Paths (conditional_release) enabled.
set -euo pipefail
cd "$(dirname "$0")/../../.."

SLOT=${SLOT:-8}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env $mounts"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env"

rails=$(rust/scripts/rails-test-server.sh | tail -1 | sed 's/^CANVAS_EXTERNAL_SERVER=//')
rust=$(rust/scripts/rust-test-server.sh | tail -1 | sed 's/^CANVAS_EXTERNAL_SERVER=//')

docker exec -i canvas-lms-postgres-1 psql -U postgres -d "canvas_test_$SLOT" -q -c "
DO \$\$ DECLARE r record; has_rows bool; tbls text[] := '{}';
BEGIN
  FOR r IN SELECT tablename FROM pg_tables WHERE schemaname = 'public'
    AND tablename NOT IN ('schema_migrations','ar_internal_metadata','switchman_shards','roles','versions') LOOP
    EXECUTE format('SELECT EXISTS (SELECT 1 FROM public.%I)', r.tablename) INTO has_rows;
    IF has_rows THEN tbls := array_append(tbls, 'public.' || quote_ident(r.tablename)); END IF;
  END LOOP;
  IF array_length(tbls, 1) IS NOT NULL THEN EXECUTE 'TRUNCATE TABLE ' || array_to_string(tbls, ', ') || ' RESTART IDENTITY CASCADE'; END IF;
END \$\$;"
docker compose exec -T redis redis-cli -n $((SLOT + 1)) FLUSHDB >/dev/null

setup=/tmp/modules-cyoe-setup-$SLOT.json
# shellcheck disable=SC2086
docker compose run --rm -T $slot_env -e RAILS_ENV=test -e DISABLE_SPRING=1 --env-from-file rust/config/test-mode.env \
  web bundle exec rails runner rust/scripts/modules/item_sequence_cyoe_setup.rb | awk '/^\{/{line=$0} END{print line}' > "$setup"
test -s "$setup"

since=$(date -u +%Y-%m-%dT%H:%M:%SZ)
docker exec -i "$CANVAS_TEST_SERVER_NAME" python3 /usr/src/app/rust/scripts/modules/item_sequence_cyoe_diff.py \
  "$rails" "$rust" - < "$setup"
echo "=== RUST LOGS ==="
docker logs --since "$since" "$CANVAS_RUST_SERVER_NAME" 2>&1 | sed 's/\x1b\[[0-9;]*m//g' | grep -E "served=|fallback="
