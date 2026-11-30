#!/usr/bin/env bash
# Gate 1 for discussion_topic#update on a group child topic (pin-only).
set -uo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-6}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-rust/target/w14-discussions-notifications/canvas-server}
rails_env=$(rust/scripts/rails-test-server.sh | tail -1)
rust_env=$(rust/scripts/rust-test-server.sh | tail -1)
rails_url=${rails_env#CANVAS_EXTERNAL_SERVER=}; rust_url=${rust_env#CANVAS_EXTERNAL_SERVER=}
d=rust/scripts/discussions-notifications
setup=$(docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST="canvas_test_$SLOT" \
  canvas-lms-web-1 bash -c "cd /usr/src/app && bin/rails runner $d/child_pin_setup.rb" 2>/dev/null | grep '^{')
# the setup wipes the DB; Rails caches the default developer key
docker restart "canvas-test-server-$SLOT" >/dev/null
for i in $(seq 60); do curl -sf "$rails_url/health_check" >/dev/null && break; sleep 3; done
out=$(echo "$setup" | docker exec -i canvas-lms-web-1 python3 /usr/src/app/$d/child_pin.py "$rails_url" "$rust_url")
echo "$out" | grep -v '^IDS'
status=0; echo "$out" | grep -q '^DIFF' && status=1
q() { docker exec canvas-lms-postgres-1 psql -U postgres -d canvas_test_$SLOT -At -c "$1"; }
side() { q "SELECT pinned, position, editor_id, workflow_state, title FROM discussion_topics WHERE id=$2 UNION ALL SELECT pinned, position, editor_id, workflow_state, regexp_replace(title,' - g[12]','') FROM discussion_topics WHERE root_topic_id=$1 ORDER BY 5,1"; }
mapfile -t ids < <(echo "$out" | grep '^IDS')
read -r _ _ ra ca <<<"${ids[0]}"; read -r _ _ rb cb <<<"${ids[1]}"
if diff <(side $ra $ca) <(side $rb $cb); then echo "DB rows identical"; else echo "DB rows DIFF"; status=1; fi
exit $status
