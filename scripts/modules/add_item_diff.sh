#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-11}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"

rails_env=$(rust/scripts/rails-test-server.sh | tail -1)
rust_env=$(rust/scripts/rust-test-server.sh | tail -1)
rails_url=${rails_env#CANVAS_EXTERNAL_SERVER=}
rust_url=${rust_env#CANVAS_EXTERNAL_SERVER=}

setup_json=/tmp/modules-add-item-setup-$SLOT.json
docker exec -i canvas-lms-postgres-1 psql -U postgres -d "canvas_test_$SLOT" -q -c "
DO \$\$ DECLARE tbls text;
BEGIN
  SELECT string_agg('public.' || quote_ident(tablename), ', ') INTO tbls
  FROM pg_tables
  WHERE schemaname = 'public'
    AND tablename NOT IN ('schema_migrations','ar_internal_metadata','switchman_shards','roles','versions');
  IF tbls IS NOT NULL THEN
    EXECUTE 'TRUNCATE TABLE ' || tbls || ' RESTART IDENTITY CASCADE';
  END IF;
END \$\$;
"
docker compose run --rm -T $slot_env -e RAILS_ENV=test -e DISABLE_SPRING=1 --env-from-file rust/config/test-mode.env \
  web bundle exec rails runner rust/scripts/modules/add_item_setup.rb 2>/dev/null | grep '^{' > "$setup_json"

docker restart "canvas-test-server-$SLOT" >/dev/null; for i in $(seq 120); do docker compose run --rm -T --entrypoint curl web -s -o /dev/null -w "%{http_code}" "$rails_url/health_check" 2>/dev/null | grep -q 200 && break; sleep 3; done
docker compose run --rm -T -v "$setup_json:$setup_json:ro" \
  --entrypoint python3 web rust/scripts/modules/add_item_diff.py "$rails_url" "$rust_url" "$setup_json"

# Stored rows: module A (Rails) vs module B (Rust)
ma=$(python3 -c "import json;print(json.load(open('$setup_json'))['ma'])")
mb=$(python3 -c "import json;print(json.load(open('$setup_json'))['mb'])")
q="SELECT position, indent, title, content_type, content_id, url, new_tab, workflow_state, comments, context_code, tag_type, root_account_id, link_settings, associated_asset_id FROM content_tags WHERE context_module_id = %s ORDER BY position, title"
psql_q() { docker exec -i canvas-lms-postgres-1 psql -U postgres -d "canvas_test_$SLOT" -At -c "$1"; }
if diff <(psql_q "$(printf "$q" "$ma")") <(psql_q "$(printf "$q" "$mb")"); then
  echo "content_tags rows: identical ($(psql_q "SELECT count(*) FROM content_tags WHERE context_module_id = $mb") rows)"
else
  echo "content_tags rows: DIFF"
fi
