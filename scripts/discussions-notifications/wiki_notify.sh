#!/usr/bin/env bash
# Gate 1 for pages notify_of_update (Updated Wiki Page messages).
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
  canvas-lms-web-1 bash -c "cd /usr/src/app && bin/rails runner $d/wiki_notify_setup.rb" 2>/dev/null | grep '^{')
# the setup wipes the DB; Rails caches the default developer key
docker restart "canvas-test-server-$SLOT" >/dev/null
for i in $(seq 60); do curl -sf "$rails_url/health_check" >/dev/null && break; sleep 3; done
out=$(echo "$setup" | docker exec -i canvas-lms-web-1 python3 /usr/src/app/$d/wiki_notify.py "$rails_url" "$rust_url")
echo "$out" | grep -v '^IDS'
status=0; echo "$out" | grep -q '^DIFF' && status=1
q() { docker exec canvas-lms-postgres-1 psql -U postgres -d canvas_test_$SLOT -At -c "$1"; }
# every row a broadcast writes, keyed by the twin course; setup names, ids and clock stamps normalized
side() {
  q "SELECT u.name, m.\"to\", m.subject, m.delay_for, m.dispatch_at - m.created_at, m.workflow_state, m.notification_name, m.url, m.path_type, m.from_name, m.to_email, m.root_account_id IS NOT NULL, w.title, m.tableoid::regclass FROM messages m JOIN users u ON u.id = m.user_id JOIN wiki_pages w ON w.id = m.context_id AND m.context_type = 'WikiPage' WHERE w.context_id = $1 ORDER BY m.id" | sed -E "s/(teacher|student|quiet)[ab]/\1/g; s/C & [AB]/C/g; s/courses\/$1\//courses\/N\//g"
  q "SELECT u.name, n.name, p.frequency FROM notification_policies p JOIN notifications n ON n.id = p.notification_id JOIN communication_channels c ON c.id = p.communication_channel_id JOIN users u ON u.id = c.user_id JOIN enrollments e ON e.user_id = u.id WHERE e.course_id = $1 ORDER BY u.name" | sed -E "s/(teacher|student|quiet)[ab]/\1/g"
  q "SELECT j.tag, j.priority, j.max_attempts, j.queue, j.run_at - m.created_at, regexp_replace(j.handler, '[0-9]+', 'N', 'g') FROM delayed_jobs j JOIN messages m ON j.handler ~ ('(Message |id: )' || m.id || E'\n') JOIN wiki_pages w ON w.id = m.context_id WHERE w.context_id = $1 ORDER BY j.id"
}
mapfile -t ids < <(echo "$out" | grep '^IDS')
read -r _ _ ca <<<"${ids[0]}"; read -r _ _ cb <<<"${ids[1]}"
side $ca > /tmp/wn-a.txt; side $cb > /tmp/wn-b.txt
if diff /tmp/wn-a.txt /tmp/wn-b.txt; then echo "DB rows identical ($(wc -l < /tmp/wn-a.txt) rows)"; else echo "DB rows DIFF"; status=1; fi
# bodies: the course name and id are the only per-side text
for col in body html_body; do
  diff <(q "SELECT m.$col FROM messages m JOIN wiki_pages w ON w.id = m.context_id WHERE w.context_id = $ca ORDER BY m.id" | sed -E "s/C (&|&amp;) A/C/g; s/courses\/$ca\//courses\/N\//g") \
       <(q "SELECT m.$col FROM messages m JOIN wiki_pages w ON w.id = m.context_id WHERE w.context_id = $cb ORDER BY m.id" | sed -E "s/C (&|&amp;) B/C/g; s/courses\/$cb\//courses\/N\//g") >/dev/null \
    && echo "$col identical" || { echo "$col DIFF"; status=1; }
done
exit $status
