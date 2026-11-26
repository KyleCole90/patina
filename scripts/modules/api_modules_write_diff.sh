#!/usr/bin/env bash
# Gate 1: HTTP + DB parity for ContextModulesApiController#create and #update.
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

docker compose exec -T postgres psql -U postgres -d "canvas_test_$SLOT" -q <<'SQL'
DO $$ DECLARE r record; has_rows bool; tbls text[] := '{}';
BEGIN
  FOR r IN SELECT tablename FROM pg_tables WHERE schemaname = 'public'
    AND tablename NOT IN ('schema_migrations','ar_internal_metadata','switchman_shards','roles','versions') LOOP
    EXECUTE format('SELECT EXISTS (SELECT 1 FROM public.%I)', r.tablename) INTO has_rows;
    IF has_rows THEN tbls := array_append(tbls, 'public.' || quote_ident(r.tablename)); END IF;
  END LOOP;
  IF array_length(tbls, 1) IS NOT NULL THEN EXECUTE 'TRUNCATE ' || array_to_string(tbls, ', ') || ' RESTART IDENTITY CASCADE'; END IF;
END $$;
SQL
docker compose exec -T redis redis-cli -n $((SLOT + 1)) FLUSHDB >/dev/null

setup=$(mktemp --tmpdir="$PWD/tmp" cma-setup.XXXXXX.json)
trap 'rm -f "$setup"' EXIT
# shellcheck disable=SC2086
docker compose run --rm -T $slot_env $mounts -e RAILS_ENV=test -e DISABLE_SPRING=1 --env-from-file rust/config/test-mode.env web \
  bundle exec rails runner rust/scripts/modules/api_modules_write_setup.rb \
  | awk '/^\{/{line=$0} END{print line}' > "$setup"

since=$(date -u +%Y-%m-%dT%H:%M:%SZ)
docker exec -i "$CANVAS_TEST_SERVER_NAME" python3 /usr/src/app/rust/scripts/modules/api_modules_write_diff.py \
  "$rails" "$rust" - < "$setup"
echo "=== RUST LOGS ==="
docker logs --since "$since" "$CANVAS_RUST_SERVER_NAME" 2>&1 | sed 's/\x1b\[[0-9;]*m//g' | grep -E "served=|fallback=" || true

ca=$(python3 -c "import json; print(json.load(open('$setup'))['a']['course'])")
cb=$(python3 -c "import json; print(json.load(open('$setup'))['b']['course'])")
ha=$(python3 -c "import json; print(json.load(open('$setup'))['ha']['course'])")
hb=$(python3 -c "import json; print(json.load(open('$setup'))['hb']['course'])")

diff_sql() {
  local label=$1 q1=$2 q2=$3
  local a b
  a=$(docker compose exec -T postgres psql -U postgres -d "canvas_test_$SLOT" -Atc "$q1")
  b=$(docker compose exec -T postgres psql -U postgres -d "canvas_test_$SLOT" -Atc "$q2")
  if [[ "$a" != "$b" ]]; then
    echo "DB DIFF ($label):"
    diff -u <(echo "$a") <(echo "$b") || true
    exit 1
  fi
  echo "$label: identical"
}

diff_sql "context_modules_std" \
  "SELECT name, position, workflow_state, unlock_at, require_sequential_progress, completion_events, requirement_count FROM context_modules WHERE context_id=$ca ORDER BY position, name" \
  "SELECT name, position, workflow_state, unlock_at, require_sequential_progress, completion_events, requirement_count FROM context_modules WHERE context_id=$cb ORDER BY position, name"

diff_sql "context_modules_hor" \
  "SELECT name, position, workflow_state, requirement_count FROM context_modules WHERE context_id=$ha ORDER BY position, name" \
  "SELECT name, position, workflow_state, requirement_count FROM context_modules WHERE context_id=$hb ORDER BY position, name"

diff_sql "content_tags_and_assets_std" \
  "SELECT m.name, t.content_type, t.title, t.workflow_state FROM content_tags t JOIN context_modules m ON m.id=t.context_module_id WHERE t.context_id=$ca ORDER BY m.name, t.title" \
  "SELECT m.name, t.content_type, t.title, t.workflow_state FROM content_tags t JOIN context_modules m ON m.id=t.context_module_id WHERE t.context_id=$cb ORDER BY m.name, t.title"
