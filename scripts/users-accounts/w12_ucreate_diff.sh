#!/usr/bin/env bash
# Wave 12 Gate 1: users#create parity. Fresh setup per side.
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:-11}
slot_env="-e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$slot"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$slot"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$slot:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
rails_url=$(rust/scripts/rails-test-server.sh | tail -1); rails_url=${rails_url#CANVAS_EXTERNAL_SERVER=}
rust_url=$(rust/scripts/rust-test-server.sh | tail -1); rust_url=${rust_url#CANVAS_EXTERNAL_SERVER=}
d=rust/scripts/users-accounts
for side in rails rust; do
  url=rails_url; [[ $side == rust ]] && url=rust_url
  docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST="canvas_test_$slot" \
    canvas-lms-web-1 bash -c "cd /usr/src/app && bin/rails runner $d/w12_ucreate_setup.rb" 2>&1 | grep '^{' | tail -1 >/tmp/w12ua-ucreate-setup.json
  docker exec -i canvas-lms-web-1 bash -c "cat >/tmp/w12ua-ucreate-setup.json && python3 /usr/src/app/$d/w12_ucreate_diff.py ${!url} /tmp/w12ua-ucreate-setup.json" </tmp/w12ua-ucreate-setup.json >/tmp/w12ua-ucreate-$side.json
  docker exec canvas-lms-postgres-1 psql -U postgres -d "canvas_test_$slot" -At -c "SELECT u.name, u.short_name, u.sortable_name, u.workflow_state, u.initial_enrollment_type, u.preferences LIKE '%accepted_terms%', cardinality(u.root_account_ids), u.time_zone, u.locale, length(u.uuid), length(u.lti_id), p.unique_id, p.workflow_state, p.sis_user_id, p.login_count, p.crypted_password IS NOT NULL, p.password_auto_generated, p.current_login_at IS NOT NULL, p.last_request_at IS NOT NULL, length(p.persistence_token), p.authentication_provider_id IS NOT NULL, cc.path, cc.workflow_state, length(cc.confirmation_code), (SELECT count(*) FROM user_account_associations x WHERE x.user_id = u.id), (SELECT string_agg(e.type || ':' || e.workflow_state, ',') FROM enrollments e WHERE e.user_id = u.id), (SELECT count(*) FROM user_observers o WHERE o.observer_id = u.id AND o.workflow_state = 'active') FROM users u LEFT JOIN pseudonyms p ON p.user_id = u.id LEFT JOIN communication_channels cc ON cc.user_id = u.id ORDER BY u.name, p.unique_id, cc.path" -c "SELECT 'jobs', tag, count(*) FROM delayed_jobs GROUP BY tag ORDER BY tag" -c "SELECT 'messages', count(*) FROM messages" -c "SELECT 'pairing', workflow_state, count(*) FROM observer_pairing_codes GROUP BY 1,2" -c "SELECT 'audits', count(*) FROM auditor_authentication_records" >/tmp/w12ua-ucreate-$side-db.txt
done
python3 - <<'PY'
import json
a, b = json.load(open("/tmp/w12ua-ucreate-rails.json")), json.load(open("/tmp/w12ua-ucreate-rust.json"))
same = 0
for x, y in zip(a, b):
    ok = x == y; same += ok
    print(("SAME " if ok else "DIFF ") + f"{x['case']}: {x['status']}" + ("" if ok else f"\n  rails={x}\n  rust ={y}"))
da, db = open("/tmp/w12ua-ucreate-rails-db.txt").read(), open("/tmp/w12ua-ucreate-rust-db.txt").read()
print("DB rows " + ("SAME" if da == db else "DIFF\n--- rails\n" + da + "--- rust\n" + db))
print(f"{same}/{len(a)} identical")
PY
