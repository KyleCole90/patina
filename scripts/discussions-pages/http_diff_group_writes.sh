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

setup_json=/tmp/dp-group-writes-setup-$SLOT.json
docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST="canvas_test_$SLOT" \
  canvas-lms-web-1 bash -c "cd /usr/src/app && bin/rails runner rust/scripts/discussions-pages/setup_group_writes.rb" \
  2>&1 | tee /tmp/dp-group-writes-setup-$SLOT.log | grep -v -e 'DEPRECATION WARNING' -e 'level=warning' | grep '^{' > "$setup_json"

set +e
docker exec -i -e CANVAS_DATABASE_TEST="canvas_test_$SLOT" canvas-lms-web-1 python3 /usr/src/app/rust/scripts/discussions-pages/http_diff_group_writes.py "$rails_url" "$rust_url" - "$@" < "$setup_json"
status=$?
# DB: every topic of course a / b and their groups, numbers normalized
q() { docker exec canvas-lms-postgres-1 psql -U postgres -d canvas_test_$SLOT -At -c "$1"; }
j() { python3 -c "import json;print(json.load(open('$setup_json'))['$1'])"; }
side() {
  local c=$1
  q "SELECT dt.context_type, dt.title, dt.workflow_state, dt.root_topic_id IS NOT NULL, dt.group_category_id IS NOT NULL, dt.subtopics_refreshed_at, dt.posted_at IS NOT NULL, dt.last_reply_at IS NOT NULL,        (SELECT string_agg(p.workflow_state || ':' || p.subscribed::text, ',') FROM discussion_topic_participants p WHERE p.discussion_topic_id = dt.id),        (SELECT count(*) FROM discussion_topic_materialized_views m WHERE m.discussion_topic_id = dt.id),        (SELECT count(*) FROM stream_item_instances sii JOIN stream_items si ON si.id = sii.stream_item_id WHERE si.asset_type = 'DiscussionTopic' AND si.asset_id = dt.id)      FROM discussion_topics dt      WHERE (dt.context_type = 'Course' AND dt.context_id = $c) OR (dt.context_type = 'Group' AND dt.context_id IN (SELECT id FROM groups WHERE context_type = 'Course' AND context_id = $c))      ORDER BY dt.context_type, dt.title, dt.workflow_state"
}
a=$(side "$(j course_a)"); b=$(side "$(j course_b)")
if [ -n "$a" ] && [ "$a" = "$b" ]; then echo "DB topics identical ($(echo "$a" | wc -l) rows)"; else echo "DB topics DIFF"; diff <(echo "$a") <(echo "$b"); status=1; fi
exit $status
