#!/usr/bin/env bash
# Dumps every row Rails writes when the wiki pages API duplicates a page that has
# an assignment (pass 4 design probe). Usage: SLOT=10 probe_duplicate_page.sh
set -uo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-10}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
rails_env=$(rust/scripts/rails-test-server.sh | tail -1); rails_url=${rails_env#CANVAS_EXTERNAL_SERVER=}
docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST="canvas_test_$SLOT" \
  canvas-lms-web-1 bash -c "cd /usr/src/app && bin/rails runner rust/scripts/discussions-pages/setup_pages_cr.rb" 2>/dev/null | grep '^{' > /tmp/probe-dup.json
q() { docker exec canvas-lms-postgres-1 psql -U postgres -d canvas_test_$SLOT -At -c "$1"; }
for t in versions submissions post_policies delayed_jobs assignments wiki_pages content_tags; do eval "b_$t=\$(q \"SELECT coalesce(max(id),0) FROM $t\")"; done
docker exec -i canvas-lms-web-1 python3 -c "
import json,sys,urllib.request
s=json.load(sys.stdin)
h={'Host':'www.example.com','Accept':'application/json','X-Canvas-Test-Reset':'1','X-Canvas-Test-Now':s['now'],'X-Canvas-Test-Time-Frozen':'1','Authorization':'Bearer '+s['teacher']}
r=urllib.request.Request('$rails_url/api/v1/courses/%s/pages/%s/duplicate'%(s['course_id'],s['all']),data=b'',headers=h,method='POST')
print(urllib.request.urlopen(r).read().decode()[:3000])" < /tmp/probe-dup.json
echo; echo "== new assignments"; q "SELECT row_to_json(a) FROM assignments a WHERE id > $b_assignments"
echo "== source assignment"; q "SELECT row_to_json(a) FROM assignments a WHERE id = (SELECT assignment_id FROM wiki_pages WHERE id = (SELECT max(id) FROM wiki_pages WHERE id <= $b_wiki_pages AND url = '$(python3 -c "import json;print(json.load(open('/tmp/probe-dup.json'))['all'])")'))"
echo "== new wiki pages"; q "SELECT row_to_json(p) FROM wiki_pages p WHERE id > $b_wiki_pages"
echo "== versions"; q "SELECT versionable_type, versionable_id, number, yaml FROM versions WHERE id > $b_versions ORDER BY id"
echo "== submissions"; q "SELECT assignment_id, user_id, workflow_state FROM submissions WHERE id > $b_submissions"
echo "== post_policies"; q "SELECT row_to_json(p) FROM post_policies p WHERE id > $b_post_policies"
echo "== delayed_jobs"; q "SELECT tag, strand FROM delayed_jobs WHERE id > $b_delayed_jobs"
echo "== content_tags"; q "SELECT row_to_json(c) FROM content_tags c WHERE id > $b_content_tags"
