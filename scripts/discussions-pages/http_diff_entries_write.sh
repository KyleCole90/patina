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

setup_json=/tmp/dp-entries-write-setup-$SLOT.json
docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST="canvas_test_$SLOT" \
  canvas-lms-web-1 bash -c "cd /usr/src/app && bin/rails runner rust/scripts/discussions-pages/setup_entries_write.rb" \
  2>&1 | tee /tmp/dp-entries-write-setup-$SLOT.log | grep -v -e 'DEPRECATION WARNING' -e 'level=warning' | grep '^{' > "$setup_json"

set +e
docker exec -i -e CANVAS_DATABASE_TEST="canvas_test_$SLOT" canvas-lms-web-1 python3 /usr/src/app/rust/scripts/discussions-pages/http_diff_entries_write.py "$rails_url" "$rust_url" - "$@" < "$setup_json"
status=$?
# DB side effects: topic t_a (Rails) vs t_b (Rust) and rip_a vs rip_b
j() { python3 -c "import json;print(json.load(open('$setup_json'))['$1'])"; }
q() { docker exec canvas-lms-postgres-1 psql -U postgres -d canvas_test_$SLOT -At -c "$1"; }
side() {
  local t=$1
  echo "-- entries"; q "SELECT depth, parent_id IS NULL, root_entry_id IS NULL, message, workflow_state, user_id FROM discussion_entries WHERE discussion_topic_id = $t ORDER BY id"
  echo "-- entry participants"; q "SELECT dep.user_id, dep.workflow_state, dep.forced_read_state FROM discussion_entry_participants dep JOIN discussion_entries de ON de.id = dep.discussion_entry_id WHERE de.discussion_topic_id = $t ORDER BY de.id, dep.user_id"
  echo "-- topic participants"; q "SELECT user_id, workflow_state, unread_entry_count, subscribed FROM discussion_topic_participants WHERE discussion_topic_id = $t ORDER BY user_id"
  echo "-- stream item instances"; q "SELECT sii.user_id, sii.workflow_state FROM stream_item_instances sii JOIN stream_items si ON si.id = sii.stream_item_id WHERE si.asset_type = 'DiscussionTopic' AND si.asset_id = $t ORDER BY sii.user_id"
  echo "-- stream data"; q "SELECT replace(regexp_replace(data, '(id|_at|_id|title|user_ids_that_can_see_responses)[^[:cntrl:]]*', '', 'g'), chr(34), '') FROM stream_items WHERE asset_type = 'DiscussionTopic' AND asset_id = $t"
  echo "-- mv jobs"; q "SELECT tag FROM delayed_jobs WHERE singleton = 'materialized_discussion:' || $t ORDER BY id"
  echo "-- asset accesses"; q "SELECT user_id, view_score, participate_score, action_level, asset_category, asset_group_code, membership_type FROM asset_user_accesses WHERE asset_code = 'discussion_topic_' || $t ORDER BY user_id"
  echo "-- topic"; q "SELECT last_reply_at IS NOT NULL FROM discussion_topics WHERE id = $t"
}
sub() { q "SELECT workflow_state, submission_type, submitted_at IS NOT NULL, attempt, body, grade, score, posted_at IS NULL FROM submissions WHERE assignment_id = $1 AND user_id = (SELECT user_id FROM pseudonyms WHERE id = $(j student)) ORDER BY id"; }
if diff <(sub "$(j ga_asg)") <(sub "$(j gb_asg)"); then echo "DB graded submission identical ($(sub "$(j ga_asg)"))"; else echo "DB graded submission DIFF"; status=1; fi
if diff <(sub "$(j daa_asg)") <(sub "$(j dab_asg)"); then echo "DB differentiated submission identical ($(sub "$(j daa_asg)"))"; else echo "DB differentiated submission DIFF"; status=1; fi
for pair in "t_a t_b" "rip_a rip_b" "g_a g_b" "da_a da_b"; do
  set -- $pair
  # stream data: Psych writes TimeWithZone objects and quotes some scalars; the Rust
# YAML writes plain UTC times. Compare values, not that syntax.
yaml_norm() { sed -E "s/[\"']//g; s/ +$//; /^ *(utc|zone|time|name): /d; s/ \!ruby\/object:ActiveSupport::TimeWithZone//"; }
if diff <(side "$(j $1)" | yaml_norm) <(side "$(j $2)" | yaml_norm); then echo "DB side effects identical ($1 vs $2)"; else echo "DB side effects DIFF ($1 vs $2)"; status=1; fi
done
exit $status
