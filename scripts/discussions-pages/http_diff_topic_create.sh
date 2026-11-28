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

setup_json=/tmp/dp-topic-create-setup-$SLOT.json
docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST="canvas_test_$SLOT" \
  canvas-lms-web-1 bash -c "cd /usr/src/app && bin/rails runner rust/scripts/discussions-pages/setup_entries_write.rb" \
  2>&1 | tee /tmp/dp-topic-create-setup-$SLOT.log | grep -v -e 'DEPRECATION WARNING' -e 'level=warning' | grep '^{' > "$setup_json"

set +e
out=$(docker exec -i -e CANVAS_DATABASE_TEST="canvas_test_$SLOT" canvas-lms-web-1 python3 /usr/src/app/rust/scripts/discussions-pages/http_diff_topic_create.py "$rails_url" "$rust_url" - "$@" < "$setup_json")
echo "$out" | grep -v '^IDS'
status=0; echo "$out" | grep -q '^DIFF' && status=1
q() { docker exec canvas-lms-postgres-1 psql -U postgres -d canvas_test_$SLOT -At -c "$1"; }
side() {
  echo "-- stream item instances"; q "SELECT sii.user_id, sii.workflow_state FROM stream_item_instances sii JOIN stream_items si ON si.id = sii.stream_item_id WHERE si.asset_type = 'DiscussionTopic' AND si.asset_id = $1 ORDER BY sii.user_id"
  echo "-- stream short name"; q "SELECT replace(substring(data from 'context_short_name: [^[:cntrl:]]*'), chr(34), '') FROM stream_items WHERE asset_type = 'DiscussionTopic' AND asset_id = $1"
  echo "-- stream item title"; q "SELECT replace(substring(data from 'title: [^[:cntrl:]]*'), chr(34), '') FROM stream_items WHERE asset_type = 'DiscussionTopic' AND asset_id = $1"
  echo "-- topic participants"; q "SELECT user_id, workflow_state, unread_entry_count, subscribed FROM discussion_topic_participants WHERE discussion_topic_id = $1 ORDER BY user_id"
  echo "-- topic"; q "SELECT workflow_state, type, posted_at IS NOT NULL, locked, discussion_type, require_initial_post, pinned, position IS NULL FROM discussion_topics WHERE id = $1"
  echo "-- assignment"; q "SELECT a.title, a.description, a.points_possible, a.workflow_state, a.submission_types, t.old_assignment_id = a.id FROM assignments a JOIN discussion_topics t ON t.assignment_id = a.id WHERE t.id = $1"
  echo "-- assignment versions"; q "SELECT v.number, v.yaml FROM versions v JOIN discussion_topics t ON t.assignment_id = v.versionable_id WHERE v.versionable_type = 'Assignment' AND t.id = $1 ORDER BY v.number" \
    | sed -E -e 's/id: [0-9]+/id: N/g' -e '/lti_context_id:/d' -e '/^position:/d' -e 's/(assignment_group_id|group_category_id): [0-9]+/\1: N/'
  echo "-- graded submissions and post policy"; q "SELECT (SELECT count(*) FROM submissions s WHERE s.assignment_id = t.assignment_id), (SELECT count(*) FROM post_policies p WHERE p.assignment_id = t.assignment_id) FROM discussion_topics t WHERE t.id = $1"
}
for pair in $(echo "$out" | grep '^IDS' | cut -d' ' -f2-); do
  a=${pair%%:*} b=${pair##*:}
  if diff <(side "$a") <(side "$b"); then echo "DB side effects identical ($a vs $b)"; else echo "DB side effects DIFF ($a vs $b)"; status=1; fi
  # Rails creates first, so an announcement Rust lists right after it
  pa=$(q "SELECT position FROM discussion_topics WHERE id = $a AND type = 'Announcement'"); pb=$(q "SELECT position FROM discussion_topics WHERE id = $b")
  if [[ -n $pa ]]; then if (( pb == pa + 1 )); then echo "announcement position follows ($pa, $pb)"; else echo "announcement position DIFF ($pa, $pb)"; status=1; fi; fi
done
exit $status
