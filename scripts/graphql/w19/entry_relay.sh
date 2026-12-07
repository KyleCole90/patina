#!/usr/bin/env bash
# CreateDiscussionEntry with a relay topic id, on one server, then the rows it
# wrote: SERVER=canvas-test-server-7|canvas-rust-test-server-7 entry_relay.sh SETUP.json
set -uo pipefail
J=$1; SLOT=${SLOT:-7}
q() { python3 -c "import json,sys; print(json.load(open(sys.argv[1]))[sys.argv[2]])" "$J" "$1"; }
psql() { docker exec -i canvas-lms-postgres-1 psql -tAq -U postgres -d canvas_test_${SLOT} -c "$1"; }
T=$(q topic); U=$(q student_id); P=$(q student_pid)
counts() {
  psql "select 'entries', count(*) from discussion_entries where discussion_topic_id = $T
    union all select 'entry_participants', count(*) from discussion_entry_participants p join discussion_entries e on e.id = p.discussion_entry_id where e.discussion_topic_id = $T
    union all select 'topic_participants', count(*) from discussion_topic_participants where discussion_topic_id = $T
    union all select 'asset_user_accesses', count(*) from asset_user_accesses where user_id = $U
    union all select 'stream_items', count(*) from stream_items where asset_type = 'DiscussionTopic' and asset_id = $T
    union all select 'error_reports', count(*) from error_reports
    union all select 'enrollment_activity', count(*) from enrollments where user_id = $U and last_activity_at > now() - interval '1 minute'"
}
before=$(counts)
relay=$(printf 'DiscussionTopic-%s' "$T" | base64)
doc=$(python3 - <<PY
import re
src = open("$(dirname "$0")/../../../crates/web/src/routes/graphql/ops_wave7.rs").read()
print(re.search(r'const DOC_CREATE_ENTRY_PLAIN: &str = r#"(.*?)"#;', src, re.S).group(1))
PY
)
ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}} {{end}}' "$SERVER" | awk '{print $1}')
body=$(python3 -c 'import json,sys; print(json.dumps({"operationName":"CreateDiscussionEntry","query":sys.argv[1],"variables":{"discussionTopicId":sys.argv[2],"message":"<p>w19 relay</p>"}}))' "$doc" "$relay")
curl -s -o /tmp/er_body_$SLOT -w '%{http_code}\n' -H 'Host: www.example.com' -H 'Content-Type: application/json' -H 'Accept: application/json' \
  -H 'X-Canvas-Test-Reset: 1' -H 'X-Canvas-Test-Forgery: 0' -H "X-Canvas-Test-Pseudonym: $P" --data "$body" "http://$ip:3000/api/graphql"
cat /tmp/er_body_$SLOT; echo
sleep 2
diff <(echo "$before") <(counts) | grep '^[<>]' || echo "no row count changes"
