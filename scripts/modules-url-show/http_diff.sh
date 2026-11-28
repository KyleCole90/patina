#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-8}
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

setup_json=/tmp/modules-url-show-setup-$SLOT.json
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
  web bundle exec rails runner rust/scripts/modules-url-show/setup.rb 2>/dev/null | grep '^{' > "$setup_json"

docker restart "canvas-test-server-$SLOT" "canvas-rust-test-server-$SLOT" >/dev/null
ip_url() { local h=${1#http://}; h=${h%%:*}; local ip; ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}} {{end}}' "$h" | awk '{print $1}'); echo "${1/$h/$ip}"; }
r_ip=$(ip_url "$rails_url"); for i in $(seq 120); do curl -s -o /dev/null -w '%{http_code}' "$r_ip/health_check" | grep -q 200 && break; sleep 3; done
python3 rust/scripts/modules-url-show/http_diff.py "$(ip_url "$rails_url")" "$(ip_url "$rust_url")" "$setup_json" "docker exec -i canvas-lms-postgres-1 psql -U postgres -d canvas_test_$SLOT"
