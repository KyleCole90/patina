#!/usr/bin/env bash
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
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-rust/target/w13-graphql-discussions/canvas-server}

rails_env=$(rust/scripts/rails-test-server.sh | tail -1)
rust_env=$(rust/scripts/rust-test-server.sh | tail -1)
rails_url=${rails_env#CANVAS_EXTERNAL_SERVER=}
rust_url=${rust_env#CANVAS_EXTERNAL_SERVER=}

setup_json=/tmp/gd-rest-update-setup-$SLOT.json
docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST="canvas_test_$SLOT" \
  canvas-lms-web-1 bash -c "cd /usr/src/app && bin/rails runner rust/scripts/graphql-discussions/setup_rest_update.rb" \
  2>&1 | tee /tmp/gd-rest-update-setup-$SLOT.log | grep -v -e 'DEPRECATION WARNING' -e 'level=warning' | grep '^{' > "$setup_json"

out=$(docker exec -i -e CANVAS_DATABASE_TEST="canvas_test_$SLOT" canvas-lms-web-1 python3 /usr/src/app/rust/scripts/graphql-discussions/http_diff_rest_update.py "$rails_url" "$rust_url" - < "$setup_json")
echo "$out" | grep -v '^IDS'
status=0; echo "$out" | grep -q '^DIFF' && status=1
q() { docker exec canvas-lms-postgres-1 psql -U postgres -d canvas_test_$SLOT -At -c "$1"; }
side() {
  echo "-- topic"; q "SELECT t.title, t.message, t.workflow_state, t.lock_at, t.unlock_at, t.assignment_id IS NOT NULL, t.old_assignment_id = t.assignment_id FROM discussion_topics t WHERE t.id = $1"
  echo "-- post policy"; q "SELECT p.post_manually FROM post_policies p JOIN discussion_topics t ON t.assignment_id = p.assignment_id WHERE t.id = $1"
  echo "-- assignment"; q "SELECT a.title, a.description, a.points_possible, a.grading_type, a.workflow_state, a.due_at, a.lock_at, a.unlock_at, a.submission_types, a.group_category_id, a.updated_at FROM assignments a JOIN discussion_topics t ON t.assignment_id = a.id WHERE t.id = $1"
  echo "-- old assignment"; q "SELECT a.workflow_state, a.title, (SELECT count(*) FROM versions v WHERE v.versionable_type = 'Assignment' AND v.versionable_id = a.id) FROM assignments a JOIN discussion_topics t ON t.old_assignment_id = a.id WHERE t.id = $1"
  echo "-- topic dates"; q "SELECT delayed_post_at, lock_at, workflow_state, locked FROM discussion_topics WHERE id = $1"
  echo "-- submissions"; q "SELECT count(*), max(s.workflow_state) FROM submissions s JOIN discussion_topics t ON t.assignment_id = s.assignment_id WHERE t.id = $1"
  echo "-- assignment versions (setup noise dropped: ids, lti_context_id, setup stamps, position)"
  q "SELECT v.number, v.yaml FROM versions v JOIN discussion_topics t ON t.assignment_id = v.versionable_id WHERE v.versionable_type = 'Assignment' AND t.id = $1 ORDER BY v.number" \
    | sed -E -e 's/id: [0-9]+/id: N/g' -e 's/title: G [a-z_]+( X)?/title: G/' -e 's/(assignment_group_id|group_category_id): [0-9]+/\1: N/' -e '/lti_context_id:/d' -e '/^position:/d' -e "/(utc|time): (\&1 )?$(date -u +%F) /d"
}
for pair in $(echo "$out" | grep '^IDS' | cut -d' ' -f2-); do
  a=${pair%%:*} b=${pair##*:}
  if diff <(side "$a") <(side "$b"); then echo "DB side effects identical ($a vs $b)"; else echo "DB side effects DIFF ($a vs $b)"; status=1; fi
done
exit $status
