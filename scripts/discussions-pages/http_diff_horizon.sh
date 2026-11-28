#!/usr/bin/env bash
set -uo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-10}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-rust/target/w12-discussions-pages/canvas-server}

rails_env=$(rust/scripts/rails-test-server.sh | tail -1)
rust_env=$(rust/scripts/rust-test-server.sh | tail -1)
rails_url=${rails_env#CANVAS_EXTERNAL_SERVER=}
rust_url=${rust_env#CANVAS_EXTERNAL_SERVER=}

setup_json=/tmp/dp-horizon-setup-$SLOT.json
docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST="canvas_test_$SLOT" \
  canvas-lms-web-1 bash -c "cd /usr/src/app && bin/rails runner rust/scripts/discussions-pages/setup_horizon.rb" \
  2>&1 | tee /tmp/dp-horizon-setup-$SLOT.log | grep -v -e 'DEPRECATION WARNING' -e 'level=warning' | grep '^{' > "$setup_json"

docker exec -i -e CANVAS_DATABASE_TEST="canvas_test_$SLOT" canvas-lms-web-1 python3 /usr/src/app/rust/scripts/discussions-pages/http_diff_horizon.py "$rails_url" "$rust_url" - < "$setup_json"

q() { docker exec canvas-lms-postgres-1 psql -U postgres -d canvas_test_$SLOT -At -c "$1"; }
echo "-- created pages (title, editing_roles, duration, front page)"
q "SELECT p.title, p.editing_roles, ed.duration, w.front_page_url = p.url FROM wiki_pages p JOIN wikis w ON w.id = p.wiki_id LEFT JOIN estimated_durations ed ON ed.wiki_page_id = p.id WHERE p.title LIKE 'New %' OR p.title LIKE 'Edit %' ORDER BY p.title"
echo "-- page durations"
q "SELECT p.title, ed.duration FROM wiki_pages p LEFT JOIN estimated_durations ed ON ed.wiki_page_id = p.id WHERE p.title LIKE 'Dur %' ORDER BY p.title"
