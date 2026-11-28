#!/usr/bin/env bash
set -euo pipefail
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

setup_json=/tmp/dp-pages-cr-setup-$SLOT.json
docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST="canvas_test_$SLOT" \
  canvas-lms-web-1 bash -c "cd /usr/src/app && bin/rails runner rust/scripts/discussions-pages/setup_pages_cr.rb" \
  2>&1 | tee /tmp/dp-pages-cr-setup-$SLOT.log | grep -v -e 'DEPRECATION WARNING' -e 'level=warning' | grep '^{' > "$setup_json"

docker exec -i -e CANVAS_DATABASE_TEST="canvas_test_$SLOT" canvas-lms-web-1 python3 /usr/src/app/rust/scripts/discussions-pages/http_diff_pages_cr.py "$rails_url" "$rust_url" - < "$setup_json"

q() { docker exec canvas-lms-postgres-1 psql -U postgres -d canvas_test_$SLOT -At -c "$1"; }
side() {
  # the copy of page "Dup $1": its page and assignment rows, versions, submissions, post policy.
  # Allowed difference: Psych anchors a new page version's shared Time and zone; the
  # Rust page encoder writes the same values out (equal on load), so page anchors drop.
  local pid aid
  pid=$(q "SELECT id FROM wiki_pages WHERE title = 'Dup $1 Copy'"); aid=$(q "SELECT assignment_id FROM wiki_pages WHERE id = $pid")
  echo "-- page"; q "SELECT workflow_state, body, assignment_id IS NOT NULL FROM wiki_pages WHERE id = $pid"
  echo "-- assignment"; q "SELECT to_jsonb(a) - '{id,lti_context_id,duplicate_of_id,created_at,updated_at,position}'::text[] FROM assignments a WHERE id = $aid" | sed "s/Dup $1/Dup X/g"
  echo "-- duplicate_of is the source"; q "SELECT a.duplicate_of_id = s.assignment_id FROM assignments a, wiki_pages s WHERE a.id = $aid AND s.title = 'Dup $1'"
  echo "-- versions"; q "SELECT versionable_type, number, yaml FROM versions WHERE (versionable_type = 'Assignment' AND versionable_id = $aid) OR (versionable_type = 'WikiPage' AND versionable_id = $pid) ORDER BY versionable_type, number" \
    | sed -E -e 's/(id|context_id|wiki_id|assignment_id|duplicate_of_id|assignment_group_id|user_id): [0-9]+/\1: N/g' -e "s/Dup $1/Dup X/g" -e "s/dup-$(echo $1 | tr A-Z a-z)/dup-x/g" -e '/lti_context_id:/d' -e '/^position:/d' -e '/(utc|time): (&1 )?2026-11-2[89] /d' \
    | awk '/^WikiPage\|/ { page = 1 } /^Assignment\|/ { page = 0 } { if (page && $0 ~ /^  /) next; print }'
  echo "-- submissions"; q "SELECT count(*), string_agg(DISTINCT workflow_state, ',') FROM submissions WHERE assignment_id = $aid"
  echo "-- post policy"; q "SELECT post_manually FROM post_policies WHERE assignment_id = $aid"
}
if diff <(side A) <(side B); then echo "DB duplicate identical"; else echo "DB duplicate DIFF"; fi
