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

setup_json=/tmp/dp-tz-setup-$SLOT.json
docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST="canvas_test_$SLOT" \
  canvas-lms-web-1 bash -c "cd /usr/src/app && bin/rails runner rust/scripts/discussions-pages/setup_tz.rb" \
  2>&1 | tee /tmp/dp-tz-setup-$SLOT.log | grep -v -e 'DEPRECATION WARNING' -e 'level=warning' | grep '^{' > "$setup_json"

out=$(docker exec -i -e CANVAS_DATABASE_TEST="canvas_test_$SLOT" canvas-lms-web-1 python3 /usr/src/app/rust/scripts/discussions-pages/http_diff_tz.py "$rails_url" "$rust_url" - < "$setup_json")
echo "$out" | grep -v '^IDS'
status=0; echo "$out" | grep -q '^DIFF' && status=1
q() { docker exec canvas-lms-postgres-1 psql -U postgres -d canvas_test_$SLOT -At -c "$1"; }
side() {
  echo "-- topic"; q "SELECT t.title, t.workflow_state, t.delayed_post_at, t.unlock_at, t.todo_date, t.posted_at IS NULL FROM discussion_topics t WHERE t.id = $1"
  echo "-- delayed post jobs"; q "SELECT count(*) FROM delayed_jobs WHERE handler LIKE '%DiscussionTopic%' AND handler LIKE '%id: $1%'"
}
for pair in $(echo "$out" | grep '^IDS' | cut -d' ' -f2-); do
  a=${pair%%:*} b=${pair##*:}
  if diff <(side "$a") <(side "$b"); then echo "DB side effects identical ($a vs $b)"; else echo "DB side effects DIFF ($a vs $b)"; status=1; fi
done
exit $status
