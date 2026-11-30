#!/usr/bin/env bash
# Gate 1: launch_definitions with no Site Admin account: each server creates it.
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-8}; web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}; dir=rust/scripts/grading-quizzes-smalls
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
run() { docker exec -i -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT "$web" bash -c "cd /usr/src/app && bin/rails runner -" < $dir/sa_drop.rb 2>&1 | grep '^{' | tail -1; }
q() { docker exec canvas-lms-postgres-1 psql -U postgres -d canvas_test_$SLOT -Atc "$1"; }
dump() {
  local id; id=$(q "select value from settings where name='site_admin_account_id'")
  echo "account: $(q "select row_to_json(t) from (select name, workflow_state, root_account_id is null as root, parent_account_id, default_time_zone, (uuid is not null) uuid, (lti_guid is not null) lti_guid, settings, allowed_services, external_status, allow_sis_import, account_calendar_subscription_type from accounts where id=${id:-0}) t")"
  echo "roles: $(q "select string_agg(name||'/'||base_role_type||'/'||workflow_state, ',' order by name) from roles where root_account_id=${id:-0}")"
  echo "terms: $(q "select string_agg(name||'/'||workflow_state, ',') from enrollment_terms where root_account_id=${id:-0}")"
  echo "auth: $(q "select string_agg(auth_type||'/'||workflow_state, ',') from authentication_providers where account_id=${id:-0}")"
  echo "tos: $(q "select string_agg(terms_type||'/'||passive::text, ',') from terms_of_services where account_id=${id:-0}")"
}
call() { curl -s -m 60 -H 'Host: www.example.com' -H 'X-Canvas-Test-Reset: 1' -H "X-Canvas-Test-Domain-Root-Account: $1" -H "X-Canvas-Test-Pseudonym: $2" "http://$3:3000/api/v1/courses/$4/lti_apps/launch_definitions?placements[]=course_navigation" -w ' %{http_code}'; }
S=$(run); read -r root c t < <(python3 -c 'import json,sys;d=json.loads(sys.argv[1]);print(d["root"],d["c"],d["t"])' "$S")
ra=$(call $root $t "$(ip canvas-test-server-$SLOT)" $c); da=$(dump)
S=$(run); read -r root c t < <(python3 -c 'import json,sys;d=json.loads(sys.argv[1]);print(d["root"],d["c"],d["t"])' "$S")
ru=$(call $root $t "$(ip canvas-rust-test-server-$SLOT)" $c); du=$(dump)
same=0
[[ $ra == "$ru" ]] && same=$((same+1)) || echo "DIFF response rails=$ra rust=$ru"
[[ $da == "$du" ]] && same=$((same+1)) || diff <(echo "$da") <(echo "$du")
echo "response: $ra"; echo "$da"
echo "$same of 2 identical"
