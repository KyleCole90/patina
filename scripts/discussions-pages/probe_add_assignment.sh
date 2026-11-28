#!/usr/bin/env bash
# Dumps every row Rails writes when a REST topic update adds an assignment
# (pass 3 design probe for the bare create). Usage: SLOT=10 probe_add_assignment.sh
set -uo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-10}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
rails_env=$(rust/scripts/rails-test-server.sh | tail -1); rails_url=${rails_env#CANVAS_EXTERNAL_SERVER=}
docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST="canvas_test_$SLOT" \
  canvas-lms-web-1 bash -c "cd /usr/src/app && bin/rails runner rust/scripts/discussions-pages/setup_graded_update.rb" 2>/dev/null | grep '^{' > /tmp/probe-setup.json
q() { docker exec canvas-lms-postgres-1 psql -U postgres -d canvas_test_$SLOT -At -c "$1"; }
before=$(q "SELECT coalesce(max(id),0) FROM versions"); bjob=$(q "SELECT coalesce(max(id),0) FROM delayed_jobs"); bsub=$(q "SELECT coalesce(max(id),0) FROM submissions")
tid=$(python3 -c "import json;print(json.load(open('/tmp/probe-setup.json'))['pairs']['add'][0])")
docker exec -i canvas-lms-web-1 python3 - "$rails_url" < /dev/null >/dev/null 2>&1
python3 - "$rails_url" "$tid" <<'PY' > /tmp/probe-resp.json
import json, sys, urllib.request
s = json.load(open("/tmp/probe-setup.json")); base, tid = sys.argv[1], sys.argv[2]
PY
docker exec -i canvas-lms-web-1 python3 -c "
import json,sys,urllib.request
s=json.load(sys.stdin); tid=s['pairs']['add'][0]
h={'Host':'www.example.com','Accept':'application/json','Content-Type':'application/json','X-Canvas-Test-Reset':'1','X-Canvas-Test-Now':s['now'],'X-Canvas-Test-Time-Frozen':'1','Authorization':'Bearer '+s['teacher']}
r=urllib.request.Request('$rails_url/api/v1/courses/%s/discussion_topics/%s'%(s['course_id'],tid),data=json.dumps({'assignment':{'set_assignment':True,'points_possible':10}}).encode(),headers=h,method='PUT')
print(urllib.request.urlopen(r).status)" < /tmp/probe-setup.json
aid=$(q "SELECT assignment_id FROM discussion_topics WHERE id = $tid")
echo "topic $tid assignment $aid"
echo "== assignment row"; q "SELECT row_to_json(a) FROM assignments a WHERE id = $aid"
echo "== versions written"; q "SELECT id, versionable_type, versionable_id, number FROM versions WHERE id > $before ORDER BY id"
echo "== assignment versions yaml"; q "SELECT number, yaml FROM versions WHERE versionable_type='Assignment' AND versionable_id=$aid ORDER BY number"
echo "== submissions"; q "SELECT id, user_id, workflow_state FROM submissions WHERE assignment_id = $aid"
echo "== post_policies"; q "SELECT row_to_json(p) FROM post_policies p WHERE assignment_id = $aid"
echo "== delayed jobs for it"; q "SELECT tag, strand FROM delayed_jobs WHERE handler LIKE '%Assignment%' AND handler LIKE '%id: $aid%'"
echo "== topic"; q "SELECT assignment_id, old_assignment_id, updated_at FROM discussion_topics WHERE id = $tid"
echo "== delayed jobs written"; q "SELECT tag, strand, singleton, run_at FROM delayed_jobs WHERE id > $bjob ORDER BY id"
