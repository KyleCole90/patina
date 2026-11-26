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

setup_json=/tmp/modules-update-item-setup-$SLOT.json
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
  web bundle exec rails runner rust/scripts/modules/update_item_setup.rb 2>/dev/null | grep '^{' > "$setup_json"

docker compose run --rm -T -v "$setup_json:$setup_json:ro" \
  --entrypoint python3 web rust/scripts/modules/update_item_diff.py "$rails_url" "$rust_url" "$setup_json"

psql_q() { docker exec -i canvas-lms-postgres-1 psql -U postgres -d "canvas_test_$SLOT" -At -c "$1"; }

# Compare DB state for courses A vs B and HA vs HB, plus teacher_a vs teacher_b preferences
read -r ca cb ha hb ta tb < <(python3 -c "import json; d=json.load(open('$setup_json')); print(d['a']['course'], d['b']['course'], d['ha']['course'], d['hb']['course'], d['teacher_a_id'], d['teacher_b_id'])")

check_diff() {
  local label=$1 q1=$2 q2=$3
  if diff -u <(psql_q "$q1") <(psql_q "$q2"); then
    echo "$label: identical"
  else
    echo "$label: DIFF"
    exit 1
  fi
}

check_diff "content_tags (std)" \
  "SELECT position, indent, title, content_type, url, new_tab, workflow_state FROM content_tags WHERE context_id = $ca ORDER BY content_type, position, id" \
  "SELECT position, indent, title, content_type, url, new_tab, workflow_state FROM content_tags WHERE context_id = $cb ORDER BY content_type, position, id"

check_diff "assignments/quizzes/discussions/wiki_pages (std)" \
  "SELECT 'a', title FROM assignments WHERE context_id = $ca UNION ALL SELECT 'q', title FROM quizzes WHERE context_id = $ca UNION ALL SELECT 'd', title FROM discussion_topics WHERE context_id = $ca UNION ALL SELECT 'w', title || '|' || url FROM wiki_pages WHERE context_id = $ca ORDER BY 1, 2" \
  "SELECT 'a', title FROM assignments WHERE context_id = $cb UNION ALL SELECT 'q', title FROM quizzes WHERE context_id = $cb UNION ALL SELECT 'd', title FROM discussion_topics WHERE context_id = $cb UNION ALL SELECT 'w', title || '|' || url FROM wiki_pages WHERE context_id = $cb ORDER BY 1, 2"

check_diff "wiki_page_lookups (std)" \
  "SELECT slug FROM wiki_page_lookups WHERE context_id = $ca ORDER BY slug" \
  "SELECT slug FROM wiki_page_lookups WHERE context_id = $cb ORDER BY slug"

check_diff "estimated_durations (horizon)" \
  "SELECT duration, (assignment_id IS NOT NULL), (attachment_id IS NOT NULL), (wiki_page_id IS NOT NULL), (quiz_id IS NOT NULL), (content_tag_id IS NOT NULL) FROM estimated_durations WHERE assignment_id IN (SELECT id FROM assignments WHERE context_id = $ha) OR attachment_id IN (SELECT id FROM attachments WHERE context_id = $ha) OR wiki_page_id IN (SELECT id FROM wiki_pages WHERE context_id = $ha) OR quiz_id IN (SELECT id FROM quizzes WHERE context_id = $ha) OR content_tag_id IN (SELECT id FROM content_tags WHERE context_id = $ha) ORDER BY 1,2,3,4,5,6" \
  "SELECT duration, (assignment_id IS NOT NULL), (attachment_id IS NOT NULL), (wiki_page_id IS NOT NULL), (quiz_id IS NOT NULL), (content_tag_id IS NOT NULL) FROM estimated_durations WHERE assignment_id IN (SELECT id FROM assignments WHERE context_id = $hb) OR attachment_id IN (SELECT id FROM attachments WHERE context_id = $hb) OR wiki_page_id IN (SELECT id FROM wiki_pages WHERE context_id = $hb) OR quiz_id IN (SELECT id FROM quizzes WHERE context_id = $hb) OR content_tag_id IN (SELECT id FROM content_tags WHERE context_id = $hb) ORDER BY 1,2,3,4,5,6"

check_diff "user_preference_values" \
  "SELECT key, sub_key, value FROM user_preference_values WHERE user_id = $ta ORDER BY key" \
  "SELECT key, sub_key, value FROM user_preference_values WHERE user_id = $tb ORDER BY key"

check_diff "users.preferences" \
  "SELECT preferences FROM users WHERE id = $ta" \
  "SELECT preferences FROM users WHERE id = $tb"
